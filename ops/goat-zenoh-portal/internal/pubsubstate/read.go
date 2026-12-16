package pubsubstate

import (
	"bytes"
	"fmt"
	"io"
	"os"
	"path"
	"strings"

	"gopkg.in/yaml.v3"
)

const emptyMarker = ".empty"

// ReadRepo returns desired state only after verifying the complete export.
// An empty map authorizes removals, so never return partial state on error.
func ReadRepo(rootDir string) (map[string]*VendorState, error) {
	root, err := os.OpenRoot(rootDir)
	if err != nil {
		return nil, err
	}
	defer root.Close()
	info, err := root.Lstat(ManifestFile)
	if err != nil {
		return nil, err
	}
	if !info.Mode().IsRegular() {
		return nil, fmt.Errorf("%s must be a regular file", ManifestFile)
	}
	b, err := root.ReadFile(ManifestFile)
	if err != nil {
		return nil, err
	}
	// Omitted and null counts must not look like explicit zero counts.
	m := Manifest{VendorCount: -1, TopicCount: -1, SchemaCount: -1, ExampleCount: -1}
	if err := decodeDocument(ManifestFile, b, &m); err != nil {
		return nil, err
	}
	if m.SchemaVersion != CurrentSchemaVersion {
		return nil, fmt.Errorf("unsupported snapshot schema version %d", m.SchemaVersion)
	}
	files := snapshotFiles{}
	digest, err := hashVendors(root, files)
	if err != nil {
		return nil, fmt.Errorf("read vendors tree: %w", err)
	}
	if digest != m.ContentSHA256 {
		return nil, fmt.Errorf("vendors tree does not match %s content_sha256", ManifestFile)
	}
	return files.decode(m)
}

func decodeDocument(name string, b []byte, into any) error {
	dec := yaml.NewDecoder(bytes.NewReader(b))
	if err := dec.Decode(into); err != nil {
		return fmt.Errorf("%s: %w", name, err)
	}
	if dec.Decode(new(yaml.Node)) != io.EOF {
		return fmt.Errorf("%s: expected one YAML document", name)
	}
	return nil
}

// Consume each exported file once. Anything left over could be a record
// that the reader skipped and the reconciler would otherwise remove.
type snapshotFiles map[string][]byte

func (f snapshotFiles) take(name string) ([]byte, error) {
	b, ok := f[name]
	if !ok {
		return nil, fmt.Errorf("missing snapshot file %s", name)
	}
	delete(f, name)
	return b, nil
}

func (f snapshotFiles) decode(m Manifest) (map[string]*VendorState, error) {
	state := map[string]*VendorState{}
	marker := path.Join(VendorsDirName, emptyMarker)
	if b, ok := f[marker]; ok {
		if len(b) != 0 || len(f) != 1 {
			return nil, fmt.Errorf("invalid empty snapshot marker %s", marker)
		}
		delete(f, marker)
	}
	// Match identities to their unique paths before indexing by prefix/key.
	// A topic can also be the parent directory of another topic.
	for name, b := range f {
		if path.Base(name) != VendorFile {
			continue
		}
		var v VendorDoc
		if err := decodeDocument(name, b, &v); err != nil {
			return nil, err
		}
		if v.Prefix == "" || name != VendorsDirName+"/"+v.Prefix+"/"+VendorFile || strings.Contains(v.Prefix, "/") {
			return nil, fmt.Errorf("%s: vendor prefix does not match directory", name)
		}
		state[v.Prefix] = &VendorState{Vendor: v, Topics: map[string]*TopicState{}}
		delete(f, name)
	}
	topics := map[string]*TopicState{}
	for name, b := range f {
		if path.Base(name) != TopicFile {
			continue
		}
		var t TopicDoc
		if err := decodeDocument(name, b, &t); err != nil {
			return nil, err
		}
		prefix, suffix, ok := strings.Cut(t.KeyPattern, "/")
		dir := path.Dir(name)
		if !ok || state[prefix] == nil || dir != VendorsDirName+"/"+prefix+"/"+TopicsDirName+"/"+suffix {
			return nil, fmt.Errorf("%s: topic key does not match vendor and path", name)
		}
		ts := &TopicState{Topic: t, Schemas: map[string]SchemaBlob{}, Examples: map[string]ExampleBlob{}}
		state[prefix].Topics[t.KeyPattern] = ts
		topics[dir] = ts
		delete(f, name)
	}
	for name, b := range f {
		if !strings.HasSuffix(name, ".meta.yaml") {
			continue
		}
		dir := path.Dir(name)
		ts := topics[path.Dir(dir)]
		if ts == nil {
			return nil, fmt.Errorf("%s: missing parent topic", name)
		}
		if err := f.readBlob(name, b, ts); err != nil {
			return nil, err
		}
		delete(f, name)
	}
	for name := range f {
		return nil, fmt.Errorf("unexpected snapshot file %s", name)
	}
	schemas, examples := 0, 0
	for _, ts := range topics {
		schemas += len(ts.Schemas)
		examples += len(ts.Examples)
	}
	if len(state) != m.VendorCount || len(topics) != m.TopicCount || schemas != m.SchemaCount || examples != m.ExampleCount {
		return nil, fmt.Errorf("%s counts missing or inconsistent with snapshot (vendors=%d topics=%d schemas=%d examples=%d)", ManifestFile, len(state), len(topics), schemas, examples)
	}
	return state, nil
}

func (f snapshotFiles) readBlob(name string, b []byte, ts *TopicState) error {
	stem := strings.TrimSuffix(name, ".meta.yaml")
	id := strings.TrimSuffix(path.Base(name), ".meta.yaml")
	if id == "" {
		return fmt.Errorf("%s: empty metadata identifier", name)
	}
	switch path.Base(path.Dir(name)) {
	case SchemasDirName:
		var sm SchemaMeta
		if err := decodeDocument(name, b, &sm); err != nil {
			return err
		}
		if sm.Version != id {
			return fmt.Errorf("%s: schema version does not match filename", name)
		}
		body, err := f.take(stem + "." + schemaExtForFormat(sm.Format))
		if err != nil {
			return err
		}
		// The design permits a human-readable source beside the descriptor.
		// It is covered by the digest but is not uploaded to the portal.
		if sm.Format == "protobuf-fds" {
			delete(f, stem+".proto")
		}
		ts.Schemas[id] = SchemaBlob{Meta: sm, Body: body}
	case ExamplesDirName:
		var em ExampleMeta
		if err := decodeDocument(name, b, &em); err != nil {
			return err
		}
		if em.Language != id {
			return fmt.Errorf("%s: example language does not match filename", name)
		}
		ext, ok := LangExtension[id]
		if !ok {
			ext = "txt"
		}
		body, err := f.take(stem + "." + ext)
		if err != nil {
			return err
		}
		ts.Examples[id] = ExampleBlob{Meta: em, Code: string(body)}
	default:
		return fmt.Errorf("unexpected metadata %s", name)
	}
	return nil
}
