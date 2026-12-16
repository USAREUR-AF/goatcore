package pubsubstate

import (
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

// TestWriteReadRoundTrip verifies that an in-memory state survives a
// write-then-read cycle byte-for-byte.
func TestWriteReadRoundTrip(t *testing.T) {
	tmp := t.TempDir()
	now := int64(1_700_000_000)

	state := map[string]*VendorState{
		"notional": {
			Vendor: VendorDoc{
				Prefix:      "notional",
				DisplayName: "Notional Trial Vendor",
				Synthetic:   true,
				ApprovedAt:  ptrInt64(now - 3600),
				Approver:    ptrStr("operator"),
			},
			Topics: map[string]*TopicState{
				"notional/tarsier/alpha-fob/cam/v1": {
					Topic: TopicDoc{
						KeyPattern:       "notional/tarsier/alpha-fob/cam/v1",
						Format:           "protobuf:notional.tracks_demo.v1.Entity",
						SchemaRef:        "notional/tarsier/alpha-fob/cam/v1@v1",
						Description:      "Notional EO/IR track stream",
						PublishToStorage: true,
					},
					Schemas: map[string]SchemaBlob{
						"v1": {
							Meta: SchemaMeta{
								Version:       "v1",
								Compatibility: "backward",
								Format:        "protobuf-fds",
								SizeBytes:     12,
								SHA256:        "deadbeef",
								UploadedAt:    now - 1800,
								UploadedBy:    "notional",
							},
							Body: []byte("FDSBYTES1234"),
						},
					},
					Examples: map[string]ExampleBlob{
						"python": {
							Meta: ExampleMeta{Language: "python", UpdatedAt: now - 600, UpdatedBy: "vendor"},
							Code: "import zenoh\n# example\n",
						},
					},
				},
			},
		},
	}

	mfst, err := WriteRepo(tmp, state, "0.1.0-test", now)
	if err != nil {
		t.Fatalf("WriteRepo: %v", err)
	}
	if mfst.VendorCount != 1 || mfst.TopicCount != 1 || mfst.SchemaCount != 1 || mfst.ExampleCount != 1 {
		t.Errorf("manifest counts wrong: %+v", mfst)
	}
	if mfst.ContentSHA256 == "" {
		t.Error("manifest content_sha256 empty")
	}

	read, err := ReadRepo(tmp)
	if err != nil {
		t.Fatalf("ReadRepo: %v", err)
	}
	if !reflect.DeepEqual(read, state) {
		t.Errorf("round-trip mismatch:\nwrote %+v\nread  %+v", state, read)
	}

	// Re-reading + re-writing must produce the same hash.
	mfst2, err := WriteRepo(tmp, state, "0.1.0-test", now)
	if err != nil {
		t.Fatalf("second WriteRepo: %v", err)
	}
	if mfst2.ContentSHA256 != mfst.ContentSHA256 {
		t.Errorf("non-deterministic hash: %s vs %s", mfst.ContentSHA256, mfst2.ContentSHA256)
	}
}

// TestKeyPatternToPathSegments rejects malformed keys.
func TestKeyPatternToPathSegments(t *testing.T) {
	cases := []struct {
		name    string
		vendor  string
		key     string
		want    []string
		wantErr bool
	}{
		{"happy", "notional", "notional/tarsier/alpha-fob/cam/v1", []string{"tarsier", "alpha-fob", "cam", "v1"}, false},
		{"vendor-mismatch", "notional", "caracal/tarsier/v1", nil, true},
		{"empty-segment", "notional", "notional//cam/v1", nil, true},
		{"too-short", "notional", "notional", nil, true},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got, err := topicKeyToPathSegments(tc.vendor, tc.key)
			if tc.wantErr {
				if err == nil {
					t.Errorf("expected error, got %v", got)
				}
				return
			}
			if err != nil {
				t.Fatalf("unexpected error: %v", err)
			}
			if !reflect.DeepEqual(got, tc.want) {
				t.Errorf("got %v, want %v", got, tc.want)
			}
		})
	}
}

// TestHashTreeDeterministic verifies that the same content produces the
// same hash regardless of file write order.
func TestHashTreeDeterministic(t *testing.T) {
	tmp := t.TempDir()
	state := map[string]*VendorState{
		"a": {
			Vendor: VendorDoc{Prefix: "a", DisplayName: "A"},
			Topics: map[string]*TopicState{
				"a/x/v1": {Topic: TopicDoc{KeyPattern: "a/x/v1", Format: "json"}},
				"a/y/v1": {Topic: TopicDoc{KeyPattern: "a/y/v1", Format: "json"}},
			},
		},
		"b": {
			Vendor: VendorDoc{Prefix: "b", DisplayName: "B"},
			Topics: map[string]*TopicState{
				"b/z/v1": {Topic: TopicDoc{KeyPattern: "b/z/v1", Format: "json"}},
			},
		},
	}
	if _, err := WriteRepo(tmp, state, "v", 0); err != nil {
		t.Fatal(err)
	}
	h1, err := HashTree(tmp)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := WriteRepo(tmp, state, "v", 0); err != nil {
		t.Fatal(err)
	}
	h2, err := HashTree(tmp)
	if err != nil {
		t.Fatal(err)
	}
	if h1 != h2 {
		t.Errorf("hash drift: %s vs %s", h1, h2)
	}
}

func ptrInt64(v int64) *int64 { return &v }
func ptrStr(s string) *string { return &s }

func TestReadRepoRejectsIncompleteSnapshots(t *testing.T) {
	for _, tc := range []string{"missing root", "missing vendors", "empty checkout", "missing manifest", "bad YAML", "wrong version", "omitted count", "null count", "wrong count", "missing vendor", "missing topic", "same count edit", "symlink", "wrong prefix", "wrong key", "extra file"} {
		t.Run(tc, func(t *testing.T) {
			root := t.TempDir()
			state := map[string]*VendorState{
				"test": {Vendor: VendorDoc{Prefix: "test"}, Topics: map[string]*TopicState{
					"test/sample": {Topic: TopicDoc{KeyPattern: "test/sample", Format: "json"}},
				}},
			}
			m, err := WriteRepo(root, state, "test", 1)
			if err != nil {
				t.Fatal(err)
			}
			vendors := filepath.Join(root, VendorsDirName)
			vendor := filepath.Join(vendors, "test")
			manifest := filepath.Join(root, ManifestFile)
			must := func(err error) {
				t.Helper()
				if err != nil {
					t.Fatal(err)
				}
			}
			change := func(old, new string) {
				b, err := os.ReadFile(manifest)
				must(err)
				if !strings.Contains(string(b), old) {
					t.Fatal("missing field", old)
				}
				must(os.WriteFile(manifest, []byte(strings.Replace(string(b), old, new, 1)), 0600))
			}
			switch tc {
			case "missing root":
				root = filepath.Join(root, "absent")
			case "missing vendors":
				must(os.Rename(vendors, vendors+".old"))
			case "empty checkout":
				root = t.TempDir()
			case "missing manifest":
				must(os.Remove(manifest))
			case "bad YAML":
				must(os.WriteFile(manifest, []byte("["), 0600))
			case "wrong version":
				m.SchemaVersion++
				must(writeYAML(manifest, m))
			case "omitted count":
				change("schema_count: 0", "")
			case "null count":
				change("example_count: 0", "example_count: null")
			case "wrong count":
				m.TopicCount++
				must(writeYAML(manifest, m))
			case "missing vendor":
				must(os.Rename(vendor, filepath.Join(root, "old")))
			case "missing topic":
				must(os.Rename(filepath.Join(vendor, TopicsDirName), filepath.Join(root, "old")))
			case "same count edit":
				must(writeYAML(filepath.Join(vendor, VendorFile), VendorDoc{Prefix: "test", DisplayName: "changed"}))
			case "symlink":
				must(os.Rename(vendors, vendors+".old"))
				must(os.Symlink(vendors+".old", vendors))
			case "wrong prefix", "wrong key", "extra file":
				switch tc {
				case "wrong prefix":
					must(writeYAML(filepath.Join(vendor, VendorFile), VendorDoc{Prefix: "other"}))
				case "wrong key":
					must(writeYAML(filepath.Join(vendor, TopicsDirName, "sample", TopicFile), TopicDoc{KeyPattern: "test/other"}))
				case "extra file":
					must(os.WriteFile(filepath.Join(vendors, "unexpected"), nil, 0600))
				}
				m.ContentSHA256, err = HashTree(root)
				must(err)
				must(writeYAML(manifest, m))
			}
			if got, err := ReadRepo(root); err == nil || got != nil {
				t.Fatalf("invalid input returned state=%v err=%v", got, err)
			}
		})
	}
}

func TestEmptyExport(t *testing.T) {
	root := t.TempDir()
	for _, state := range []map[string]*VendorState{{}, {"demo": {Vendor: VendorDoc{Prefix: "demo"}}}, {}} {
		m, err := WriteRepo(root, state, "test", 1)
		if err != nil {
			t.Fatal(err)
		}
		got, err := ReadRepo(root)
		if err != nil || len(got) != len(state) {
			t.Fatalf("got %v, %v", got, err)
		}
		marker := filepath.Join(root, VendorsDirName, ".empty")
		if len(state) > 0 {
			if _, err := os.Stat(marker); !os.IsNotExist(err) {
				t.Fatal("populated export retained marker")
			}
			continue
		}
		// Old tar exports contain a real empty directory, with no marker.
		if err := os.Remove(marker); err != nil {
			t.Fatal(err)
		}
		m.ContentSHA256, err = HashTree(root)
		if err != nil {
			t.Fatal(err)
		}
		if err := writeYAML(filepath.Join(root, ManifestFile), m); err != nil {
			t.Fatal(err)
		}
		if got, err := ReadRepo(root); err != nil || len(got) != 0 {
			t.Fatalf("old export: %v, %v", got, err)
		}
		if err := os.Remove(filepath.Join(root, VendorsDirName)); err != nil {
			t.Fatal(err)
		}
		if got, err := ReadRepo(root); err == nil || got != nil {
			t.Fatal("accepted missing vendors with valid empty manifest")
		}
	}
}

func TestReadRepoNestedTopicsAndSchemaSource(t *testing.T) {
	root := t.TempDir()
	state := map[string]*VendorState{"demo": {
		Vendor: VendorDoc{Prefix: "demo"},
		Topics: map[string]*TopicState{
			"demo/a":   {Topic: TopicDoc{KeyPattern: "demo/a"}},
			"demo/a/b": {Topic: TopicDoc{KeyPattern: "demo/a/b"}, Schemas: map[string]SchemaBlob{"v1": {Meta: SchemaMeta{Version: "v1", Format: "protobuf-fds"}, Body: []byte("descriptor")}}},
		},
	}}
	m, err := WriteRepo(root, state, "test", 1)
	if err != nil {
		t.Fatal(err)
	}
	dir := filepath.Join(root, "vendors", "demo", "topics", "a", "b", "schemas")
	if err := os.WriteFile(filepath.Join(dir, "v1.proto"), []byte("message Example {}"), 0600); err != nil {
		t.Fatal(err)
	}
	refresh := func() {
		t.Helper()
		m.ContentSHA256, err = HashTree(root)
		if err != nil {
			t.Fatal(err)
		}
		if err := writeYAML(filepath.Join(root, ManifestFile), m); err != nil {
			t.Fatal(err)
		}
	}
	refresh()
	got, err := ReadRepo(root)
	if err != nil {
		t.Fatal(err)
	}
	topics := got["demo"].Topics
	if len(topics) != 2 || string(topics["demo/a/b"].Schemas["v1"].Body) != "descriptor" {
		t.Fatal("missing nested topic or wrong schema body")
	}
	if err := os.Remove(filepath.Join(dir, "v1.fds")); err != nil {
		t.Fatal(err)
	}
	refresh()
	if got, err := ReadRepo(root); err == nil || got != nil {
		t.Fatal("accepted schema without descriptor")
	}
}
