package registry

import (
	"context"
	"reflect"
	"testing"
	"time"
)

func fp(b byte) [16]byte { return [16]byte{b} }

func TestMatchCountedPairsEachCountedEventOnce(t *testing.T) {
	counted := []AuditEventMark{{fp(1), 1000}, {fp(1), 1000}, {fp(2), 5000}}
	marks := []AuditEventMark{
		{fp(1), 1001}, // 1 ms off: the two exact copies below take both counted events
		{fp(1), 1000}, // copy of a counted event
		{fp(1), 1000}, // copy of the other one
		{fp(2), 5101}, // 101 ms off: past the tolerance
		{fp(3), 1000}, // a fingerprint nothing holds
	}
	got := matchCounted(marks, counted, 100)
	want := []bool{false, true, true, false, false}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("matchCounted = %v, want %v", got, want)
	}
}

// The closest times pair first, whatever order the object lists its lines in,
// so a copy takes the counted event and a real repeat 90 ms later counts.
func TestMatchCountedClosestFirst(t *testing.T) {
	counted := []AuditEventMark{{fp(1), 1000}}
	marks := []AuditEventMark{{fp(1), 1090}, {fp(1), 1000}}
	if got, want := matchCounted(marks, counted, 100), []bool{false, true}; !reflect.DeepEqual(got, want) {
		t.Fatalf("matchCounted = %v, want %v", got, want)
	}
}

func TestMarksRoundTrip(t *testing.T) {
	in := []AuditEventMark{{fp(7), 1779364860123}, {fp(255), 0}, {fp(1), -5}}
	out, err := unpackMarks(packMarks(in))
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(in, out) {
		t.Fatalf("round trip = %v, want %v", out, in)
	}
	if _, err := unpackMarks(make([]byte, markSize+1)); err == nil {
		t.Fatal("unpackMarks took a partial mark")
	}
}

// ApplyAuditObject takes each matched mark off its own org's delta, and a
// second application of one key (a cleared cursor) adds nothing.
func TestApplyAuditObjectCountsEachEventOnce(t *testing.T) {
	r := testRegistry(t)
	ctx := context.Background()
	for _, p := range []string{"aardwolf", "otter"} {
		if err := r.CreateVendor(ctx, &Vendor{Prefix: p, APIKeyHash: "h"}); err != nil {
			t.Fatal(err)
		}
	}
	base := time.Date(2026, 5, 21, 12, 0, 0, 0, time.UTC).UnixMilli()
	a1, a2, o1 := AuditEventMark{fp(1), base}, AuditEventMark{fp(2), base + 10}, AuditEventMark{fp(3), base + 20}
	first := []AuditProgressUpdate{
		{Prefix: "aardwolf", LastPublishAt: base / 1000, PublishDelta: 2, Marks: []AuditEventMark{a1, a2}},
		{Prefix: "otter", LastPublishAt: base / 1000, PublishDelta: 1, Marks: []AuditEventMark{o1}},
	}
	if err := r.ApplyAuditObject(ctx, "site-A", "site-A/a", first, AuditDuplicates{}); err != nil {
		t.Fatal(err)
	}
	// Another writer's object: a copy of a2 (2 ms off), a copy of o1, and one
	// new aardwolf event.
	second := []AuditProgressUpdate{
		{Prefix: "aardwolf", LastPublishAt: base / 1000, PublishDelta: 2, Marks: []AuditEventMark{{fp(2), base + 12}, {fp(4), base + 30}}},
		{Prefix: "otter", LastPublishAt: base / 1000, PublishDelta: 1, Marks: []AuditEventMark{o1}},
	}
	if err := r.ApplyAuditObject(ctx, "site-A", "site-A/b", second, AuditDuplicates{}); err != nil {
		t.Fatal(err)
	}
	if err := r.ApplyAuditObject(ctx, "site-A", "site-A/a", first, AuditDuplicates{}); err != nil {
		t.Fatal(err)
	}
	if first[0].PublishDelta != 2 {
		t.Fatal("ApplyAuditObject changed the caller's updates")
	}
	rows, err := r.ListProgress(ctx, true)
	if err != nil {
		t.Fatal(err)
	}
	got := map[string]int64{}
	for _, row := range rows {
		got[row.Prefix] = row.PublishCount
	}
	if got["aardwolf"] != 3 || got["otter"] != 1 {
		t.Fatalf("publish_count = %v, want aardwolf 3, otter 1", got)
	}
	// Another subscriber's marks are its own: the same event there counts.
	if err := r.ApplyAuditObject(ctx, "site-B", "site-B/a", first[1:], AuditDuplicates{}); err != nil {
		t.Fatal(err)
	}
	rows, _ = r.ListProgress(ctx, true)
	for _, row := range rows {
		if row.Prefix == "otter" && row.PublishCount != 2 {
			t.Fatalf("otter publish_count = %d, want 2", row.PublishCount)
		}
	}
}
