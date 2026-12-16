package pubsubstate

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"sort"
	"strings"

	"gopkg.in/yaml.v3"
)

// VendorState is the in-memory deserialization of one vendor's directory
// — used by both the exporter (build up + write) and the reconciler
// (read + diff). Keyed-by-string maps over slices so the reconciler can
// look up a topic by key_pattern without scanning.
type VendorState struct {
	Vendor VendorDoc
	Topics map[string]*TopicState // key = key_pattern
}

// TopicState carries the schemas + examples attached to one topic.
type TopicState struct {
	Topic    TopicDoc
	Schemas  map[string]SchemaBlob // key = version label (v1, v2, ...)
	Examples map[string]ExampleBlob
}

// SchemaBlob carries one schema version's bytes + metadata.
type SchemaBlob struct {
	Meta SchemaMeta
	Body []byte
}

// ExampleBlob carries one code example's source + metadata.
type ExampleBlob struct {
	Meta ExampleMeta
	Code string
}

// VendorsDir + TopicsDirName + SchemasDirName + ExamplesDirName centralize
// the path constants. Importers reference these instead of hardcoding.
const (
	VendorsDirName  = "vendors"
	TopicsDirName   = "topics"
	SchemasDirName  = "schemas"
	ExamplesDirName = "examples"
	VendorFile      = "vendor.yaml"
	TopicFile       = "topic.yaml"
	ManifestFile    = "MANIFEST.yaml"
	ReadmeFile      = "README.md"
)

// WriteRepo replaces vendors/ and publishes a manifest of the written bytes.
func WriteRepo(rootDir string, state map[string]*VendorState, portalVersion string, generatedAt int64) (Manifest, error) {
	if err := os.MkdirAll(rootDir, 0o750); err != nil {
		return Manifest{}, fmt.Errorf("mkdir root: %w", err)
	}
	vendorsRoot := filepath.Join(rootDir, VendorsDirName)
	// Remove and rewrite from scratch; the reconciler's "current-state-only"
	// guarantee requires this.
	if err := os.RemoveAll(vendorsRoot); err != nil {
		return Manifest{}, fmt.Errorf("clean vendors dir: %w", err)
	}
	if err := os.MkdirAll(vendorsRoot, 0o750); err != nil {
		return Manifest{}, fmt.Errorf("mkdir vendors dir: %w", err)
	}

	// Git omits empty directories. Keep vendors/ in a fresh checkout and
	// cover the marker with the same digest as every other exported file.
	if len(state) == 0 {
		if err := writeFile(filepath.Join(vendorsRoot, emptyMarker), nil); err != nil {
			return Manifest{}, err
		}
	}

	var vendorCount, topicCount, schemaCount, exampleCount int
	prefixes := sortedKeys(state)
	for _, prefix := range prefixes {
		vs := state[prefix]
		vendorCount++
		vDir := filepath.Join(vendorsRoot, prefix)
		if err := os.MkdirAll(vDir, 0o750); err != nil {
			return Manifest{}, err
		}
		if err := writeYAML(filepath.Join(vDir, VendorFile), vs.Vendor); err != nil {
			return Manifest{}, err
		}
		topicsDir := filepath.Join(vDir, TopicsDirName)
		for _, key := range sortedKeys(vs.Topics) {
			ts := vs.Topics[key]
			topicCount++
			segments, err := topicKeyToPathSegments(prefix, key)
			if err != nil {
				return Manifest{}, err
			}
			tDir := filepath.Join(append([]string{topicsDir}, segments...)...)
			if err := os.MkdirAll(tDir, 0o750); err != nil {
				return Manifest{}, err
			}
			if err := writeYAML(filepath.Join(tDir, TopicFile), ts.Topic); err != nil {
				return Manifest{}, err
			}
			if len(ts.Schemas) > 0 {
				schemasDir := filepath.Join(tDir, SchemasDirName)
				if err := os.MkdirAll(schemasDir, 0o750); err != nil {
					return Manifest{}, err
				}
				for _, version := range sortedKeys(ts.Schemas) {
					sb := ts.Schemas[version]
					schemaCount++
					if err := writeYAML(filepath.Join(schemasDir, version+".meta.yaml"), sb.Meta); err != nil {
						return Manifest{}, err
					}
					ext := schemaExtForFormat(sb.Meta.Format)
					if err := writeFile(filepath.Join(schemasDir, version+"."+ext), sb.Body); err != nil {
						return Manifest{}, err
					}
				}
			}
			if len(ts.Examples) > 0 {
				examplesDir := filepath.Join(tDir, ExamplesDirName)
				if err := os.MkdirAll(examplesDir, 0o750); err != nil {
					return Manifest{}, err
				}
				for _, lang := range sortedKeys(ts.Examples) {
					eb := ts.Examples[lang]
					exampleCount++
					if err := writeYAML(filepath.Join(examplesDir, lang+".meta.yaml"), eb.Meta); err != nil {
						return Manifest{}, err
					}
					ext, ok := LangExtension[lang]
					if !ok {
						ext = "txt"
					}
					if err := writeFile(filepath.Join(examplesDir, lang+"."+ext), []byte(eb.Code)); err != nil {
						return Manifest{}, err
					}
				}
			}
		}
	}

	manifest := Manifest{
		GeneratedAt:   generatedAt,
		PortalVersion: portalVersion,
		SchemaVersion: CurrentSchemaVersion,
		VendorCount:   vendorCount,
		TopicCount:    topicCount,
		SchemaCount:   schemaCount,
		ExampleCount:  exampleCount,
	}
	hash, err := HashTree(rootDir)
	if err != nil {
		return Manifest{}, err
	}
	manifest.ContentSHA256 = hash
	if err := writeYAML(filepath.Join(rootDir, ManifestFile), manifest); err != nil {
		return Manifest{}, err
	}
	if err := writeFile(filepath.Join(rootDir, ReadmeFile), []byte(readmeBody)); err != nil {
		return Manifest{}, err
	}
	return manifest, nil
}

// HashTree walks rootDir/vendors and produces a deterministic SHA256 over
// (relative-path, body-bytes) pairs. MANIFEST.yaml + README.md are excluded
// — they are derived, not source.
func HashTree(rootDir string) (string, error) {
	root, err := os.OpenRoot(rootDir)
	if err != nil {
		return "", err
	}
	defer root.Close()
	return hashVendors(root, nil)
}

// hashVendors preserves the v1 sorted path/length/body digest. A reader
// retains exactly the bytes hashed, even if a mirror changes mid-read.
func hashVendors(root *os.Root, files map[string][]byte) (string, error) {
	var paths []string
	err := fs.WalkDir(root.FS(), VendorsDirName, func(name string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.IsDir() {
			if strings.Count(name, "/") == 1 {
				if _, err := root.Lstat(filepath.Join(name, VendorFile)); err != nil {
					return err
				}
			}
			return nil
		}
		if name == VendorsDirName || !d.Type().IsRegular() {
			return fmt.Errorf("invalid snapshot entry %s", name)
		}
		paths = append(paths, name)
		return nil
	})
	if err != nil {
		return "", err
	}
	h := sha256.New()
	sort.Strings(paths)
	for _, name := range paths {
		body, err := root.ReadFile(filepath.FromSlash(name))
		if err != nil {
			return "", err
		}
		fmt.Fprintf(h, "%s\x00%d\x00", filepath.FromSlash(name), len(body))
		h.Write(body)
		if files != nil {
			files[name] = body
		}
	}
	return hex.EncodeToString(h.Sum(nil)), nil
}

// topicKeyToPathSegments converts a Zenoh key_pattern into the on-disk
// path segments under vendors/<v>/topics/. The first segment must equal
// the vendor prefix (the registry enforces this); we strip it.
func topicKeyToPathSegments(vendorPrefix, keyPattern string) ([]string, error) {
	parts := strings.Split(keyPattern, "/")
	if len(parts) < 2 || parts[0] != vendorPrefix {
		return nil, fmt.Errorf("key_pattern %q: first segment must equal org prefix %q", keyPattern, vendorPrefix)
	}
	out := make([]string, 0, len(parts)-1)
	for _, p := range parts[1:] {
		if p == "" || p == "." || p == ".." || strings.ContainsAny(p, "/\\") {
			return nil, fmt.Errorf("key_pattern %q: invalid segment %q", keyPattern, p)
		}
		out = append(out, p)
	}
	return out, nil
}

func schemaExtForFormat(format string) string {
	switch format {
	case "protobuf-fds":
		return "fds"
	default:
		return "bin"
	}
}

func sortedKeys[V any](m map[string]V) []string {
	ks := make([]string, 0, len(m))
	for k := range m {
		ks = append(ks, k)
	}
	sort.Strings(ks)
	return ks
}

func writeYAML(path string, body any) error {
	b, err := yaml.Marshal(body)
	if err != nil {
		return err
	}
	return writeFile(path, b)
}

func writeFile(path string, body []byte) error {
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, body, 0o640); err != nil {
		return err
	}
	return os.Rename(tmp, path)
}

const readmeBody = `# pub/sub state-of-record

This repo is the current-state mirror of one site's goat-zenoh-portal
registry: every vendor, topic, schema body, and per-language code
example the portal serves.

It is rewritten in full on every export — there is no "old state" to
preserve, the git history is the only audit trail. To rebuild a site's
fabric to match this repo:

    pubsub-apply --from .

Keep MANIFEST.yaml and vendors/ together. If validation fails, retrieve a
complete export. A verified zero-vendor snapshot requires --allow-empty
to remove all vendors in scope. Review the dry run first:

    pubsub-apply --from . --dry-run

Design + rationale: docs/design/pubsub-state-as-code.md (Block 86).
`
