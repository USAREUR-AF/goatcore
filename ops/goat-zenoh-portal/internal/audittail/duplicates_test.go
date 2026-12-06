package audittail

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/registry"
)

// The audit bucket can hold one event in two objects: two writers store the
// same events during an object-store move, and a return copies whole objects
// back (docs/operations/object-store-migration.md). These tests drive the
// tailer over such a bucket and check that publish_count counts each event
// once, and two publishes that can be told apart twice.

// writerObject is one audit object as a writer stores it: each line carries
// event_id, the object's key and the line's ordinal, so two copies of one
// event in two objects differ in event_id.
func writerObject(key string, lines ...string) string {
	out := make([]string, len(lines))
	for i, l := range lines {
		out[i] = fmt.Sprintf(`{"event_id":"%s#%d",`, key, i) + strings.TrimPrefix(l, "{")
	}
	return strings.Join(out, "\n")
}

func wind(ts, payload string) string {
	return metadataFixture("aardwolf", "aardwolf/observations/wind/v1", ts, payload)
}

func dupTailer(t *testing.T, fake *fakeS3, window time.Duration) (*Tailer, *registry.Registry) {
	t.Helper()
	srv := httptest.NewTLSServer(fake.handler())
	t.Cleanup(srv.Close)
	r := openReg(t)
	if err := r.CreateVendor(context.Background(), &registry.Vendor{Prefix: "aardwolf", APIKeyHash: "h"}); err != nil {
		t.Fatalf("create vendor: %v", err)
	}
	return New(Config{
		Endpoint: srv.URL, CABundle: fixtureCA(t, srv),
		Bucket: "audit-integrity", AccessKey: "k", SecretKey: "s", SubscriberID: "site-A",
		DuplicateWindow: window,
	}, r), r
}

func publishCount(t *testing.T, r *registry.Registry) int64 {
	t.Helper()
	rows, err := r.ListProgress(context.Background(), true)
	if err != nil {
		t.Fatalf("list progress: %v", err)
	}
	for _, row := range rows {
		if row.Prefix == "aardwolf" {
			return row.PublishCount
		}
	}
	t.Fatal("no progress row for aardwolf")
	return 0
}

func countedRows(t *testing.T, r *registry.Registry) int {
	t.Helper()
	var n int
	if err := r.DB().GetContext(context.Background(), &n, `SELECT count(*) FROM audit_counted_events`); err != nil {
		t.Fatalf("count audit_counted_events: %v", err)
	}
	return n
}

// Writer A stores two events; writer B stores the same two, one stamped a
// millisecond later, plus one new event. Before this change the tailer counted
// all five lines.
func TestEventInTwoObjectsCountsOnce(t *testing.T) {
	keyA := "site-A/2026/05/21/12/1779364860000-1-v2-meta.ndjson"
	keyB := "site-A/2026/05/21/12/1779364875000-1-v2-meta.ndjson"
	fake := &fakeS3{bucket: "audit-integrity", objects: map[string]string{
		keyA: writerObject(keyA,
			wind("2026-05-21T12:00:10.000Z", "observed: 12 knots"),
			wind("2026-05-21T12:00:20.000Z", "observed: 14 knots")),
		keyB: writerObject(keyB,
			wind("2026-05-21T12:00:10.001Z", "observed: 12 knots"),
			wind("2026-05-21T12:00:20.000Z", "observed: 14 knots"),
			wind("2026-05-21T12:00:40.000Z", "observed: 15 knots")),
	}}
	tl, r := dupTailer(t, fake, 0)
	n, _, err := tl.PullOnce(context.Background())
	if err != nil {
		t.Fatalf("pull: %v", err)
	}
	if n != 5 {
		t.Fatalf("pull read %d lines, want 5", n)
	}
	if got := publishCount(t, r); got != 3 {
		t.Fatalf("publish_count = %d, want 3 (three distinct events in five lines)", got)
	}
	rows, _ := r.ListProgress(context.Background(), true)
	if want := time.Date(2026, 5, 21, 12, 0, 40, 0, time.UTC).Unix(); rows[0].LastPublishAt == nil || *rows[0].LastPublishAt != want {
		t.Fatalf("last_publish_at = %v, want %d", rows[0].LastPublishAt, want)
	}
}

// Two publishes of one payload on one key count twice when anything tells them
// apart: two lines in one object (a writer stores an event once), or times
// further apart than the tolerance. A copy beside a real repeat takes the
// counted event closest in time, so the repeat still counts.
func TestDistinguishableRepeatsCountTwice(t *testing.T) {
	key1 := "site-A/2026/05/21/12/1779364860000-1-v2-meta.ndjson"
	key2 := "site-A/2026/05/21/12/1779364920000-2-v2-meta.ndjson"
	fake := &fakeS3{bucket: "audit-integrity", objects: map[string]string{
		// Two publishes in one millisecond, both stored by one writer.
		key1: writerObject(key1,
			wind("2026-05-21T12:00:59.000Z", "status: ok"),
			wind("2026-05-21T12:00:59.000Z", "status: ok")),
		// The other writer's copy of one of them, the same payload a second
		// later, and again 150 ms after that: past the 100 ms tolerance.
		key2: writerObject(key2,
			wind("2026-05-21T12:00:59.002Z", "status: ok"),
			wind("2026-05-21T12:01:00.000Z", "status: ok"),
			wind("2026-05-21T12:01:00.150Z", "status: ok")),
	}}
	tl, r := dupTailer(t, fake, 0)
	if _, _, err := tl.PullOnce(context.Background()); err != nil {
		t.Fatalf("pull: %v", err)
	}
	if got := publishCount(t, r); got != 4 {
		t.Fatalf("publish_count = %d, want 4 (two in key1, two new in key2, one copy)", got)
	}
}

// Clearing the cursor makes the tailer read the bucket again from the start.
// The events inside the window were counted and are not counted again.
func TestCursorResetDoesNotRecountInsideWindow(t *testing.T) {
	keyA := "site-A/2026/05/21/12/1779364860000-1-v2-meta.ndjson"
	keyB := "site-A/2026/05/21/12/1779364920000-1-v2-meta.ndjson"
	fake := &fakeS3{bucket: "audit-integrity", objects: map[string]string{
		keyA: writerObject(keyA,
			wind("2026-05-21T12:00:10.000Z", "observed: 12 knots"),
			wind("2026-05-21T12:00:20.000Z", "observed: 14 knots")),
		keyB: writerObject(keyB,
			wind("2026-05-21T12:01:10.000Z", "observed: 12 knots")),
	}}
	tl, r := dupTailer(t, fake, 0)
	ctx := context.Background()
	if _, _, err := tl.PullOnce(ctx); err != nil {
		t.Fatalf("first pull: %v", err)
	}
	if got := publishCount(t, r); got != 3 {
		t.Fatalf("publish_count after first pull = %d, want 3", got)
	}
	if err := r.SetAuditCursor(ctx, "site-A", ""); err != nil {
		t.Fatalf("clear cursor: %v", err)
	}
	n, cur, err := tl.PullOnce(ctx)
	if err != nil {
		t.Fatalf("pull after reset: %v", err)
	}
	if n != 3 || cur != keyB {
		t.Fatalf("pull after reset = (%d, %q), want (3, %q): the bucket is read again", n, cur, keyB)
	}
	if got := publishCount(t, r); got != 3 {
		t.Fatalf("publish_count after cursor reset = %d, want 3", got)
	}
}

// A return to the first store copies whole objects under their own keys. The
// copies' keys are older than the cursor, so the tailer never reads them; their
// events were counted from the other store. That must stay so.
func TestCopiedObjectsOlderThanCursorAreNotRead(t *testing.T) {
	keyB := "site-A/2026/05/21/12/1779364920000-1-v2-meta.ndjson"
	fake := &fakeS3{bucket: "audit-integrity", objects: map[string]string{
		keyB: writerObject(keyB, wind("2026-05-21T12:01:10.000Z", "observed: 12 knots")),
	}}
	tl, r := dupTailer(t, fake, 0)
	ctx := context.Background()
	if _, _, err := tl.PullOnce(ctx); err != nil {
		t.Fatalf("first pull: %v", err)
	}
	copied := "site-A/2026/05/21/12/1779364900000-3-v2-meta.ndjson"
	fake.objects[copied] = writerObject(copied, wind("2026-05-21T12:01:09.000Z", "observed: 11 knots"))
	n, cur, err := tl.PullOnce(ctx)
	if err != nil {
		t.Fatalf("second pull: %v", err)
	}
	if n != 0 || cur != keyB {
		t.Fatalf("second pull = (%d, %q), want (0, %q)", n, cur, keyB)
	}
	if got := publishCount(t, r); got != 1 {
		t.Fatalf("publish_count = %d, want 1", got)
	}
}

// The marks of counted events are kept for the window behind the newest event
// applied, then deleted. A copy that arrives after its original left the window
// counts again: the bound the window buys.
func TestCountedEventsArePrunedAfterWindow(t *testing.T) {
	key1 := "site-A/2026/05/21/12/1779364860000-1-v2-meta.ndjson"
	key2 := "site-A/2026/05/21/12/1779365160000-1-v2-meta.ndjson"
	key3 := "site-A/2026/05/21/12/1779365220000-1-v2-meta.ndjson"
	fake := &fakeS3{bucket: "audit-integrity", objects: map[string]string{
		key1: writerObject(key1, wind("2026-05-21T12:00:10.000Z", "observed: 12 knots")),
		key2: writerObject(key2, wind("2026-05-21T12:05:10.000Z", "observed: 13 knots")),
	}}
	tl, r := dupTailer(t, fake, time.Minute)
	ctx := context.Background()
	if _, _, err := tl.PullOnce(ctx); err != nil {
		t.Fatalf("first pull: %v", err)
	}
	if got := countedRows(t, r); got != 1 {
		t.Fatalf("audit_counted_events holds %d rows, want 1: key1 is five minutes behind key2, past a one-minute window", got)
	}
	// A late copy of key1's event, in a newer object, counts again.
	fake.objects[key3] = writerObject(key3, wind("2026-05-21T12:00:10.000Z", "observed: 12 knots"))
	if _, _, err := tl.PullOnce(ctx); err != nil {
		t.Fatalf("second pull: %v", err)
	}
	if got := publishCount(t, r); got != 3 {
		t.Fatalf("publish_count = %d, want 3 (the copy arrived after its original left the window)", got)
	}
}

// The window is measured from the newest event the tailer applied, capped at
// the present, so one event stamped far in the future cannot empty the table.
func TestFutureEventDoesNotPruneTheWindow(t *testing.T) {
	now := time.Now().UTC()
	at := func(d time.Duration) string { return now.Add(d).Format("2006-01-02T15:04:05.000Z") }
	key1 := fmt.Sprintf("site-A/2026/05/21/12/%d-1-v2-meta.ndjson", now.Add(-time.Minute).UnixMilli())
	key2 := fmt.Sprintf("site-A/2026/05/21/12/%d-1-v2-meta.ndjson", now.UnixMilli())
	key3 := fmt.Sprintf("site-A/2026/05/21/12/%d-1-v2-meta.ndjson", now.Add(time.Second).UnixMilli())
	fake := &fakeS3{bucket: "audit-integrity", objects: map[string]string{
		key1: writerObject(key1, wind(at(-time.Minute), "observed: 12 knots")),
		key2: writerObject(key2, wind(at(240*time.Hour), "observed: 13 knots")),
	}}
	tl, r := dupTailer(t, fake, time.Hour)
	ctx := context.Background()
	if _, _, err := tl.PullOnce(ctx); err != nil {
		t.Fatalf("first pull: %v", err)
	}
	if got := countedRows(t, r); got != 2 {
		t.Fatalf("audit_counted_events holds %d rows, want 2", got)
	}
	fake.objects[key3] = writerObject(key3, wind(at(-time.Minute), "observed: 12 knots"))
	if _, _, err := tl.PullOnce(ctx); err != nil {
		t.Fatalf("second pull: %v", err)
	}
	if got := publishCount(t, r); got != 2 {
		t.Fatalf("publish_count = %d, want 2 (the copy of key1's event is recognized)", got)
	}
}

// The fingerprint ignores event_id, ts, field order and spacing, and nothing
// else: a different source, payload or key is a different event.
func TestEventMarkIdentity(t *testing.T) {
	mark := func(line string) registry.AuditEventMark {
		t.Helper()
		var fields map[string]json.RawMessage
		if err := json.Unmarshal([]byte(line), &fields); err != nil {
			t.Fatal(err)
		}
		var ts string
		_ = json.Unmarshal(fields["ts"], &ts)
		ms, ok := parseTSMillis(ts)
		return eventMark(fields, ok, ms)
	}
	base := mark(`{"event_id":"a#0","key_expr":"aardwolf/x","ts":"2026-05-21T12:00:00.000Z","src_zid":"z1","payload_hash":"sha256:01","payload_len":3}`)
	same := mark(`{ "payload_len": 3, "payload_hash":"sha256:01", "src_zid":"z1", "ts":"2026-05-21T12:00:00.002Z", "key_expr":"aardwolf/x", "event_id":"b#7"}`)
	if base.Fingerprint != same.Fingerprint {
		t.Fatal("two copies of one event have different fingerprints")
	}
	if same.AtMillis-base.AtMillis != 2 {
		t.Fatalf("time difference = %d ms, want 2", same.AtMillis-base.AtMillis)
	}
	for _, other := range []string{
		`{"event_id":"a#0","key_expr":"aardwolf/y","ts":"2026-05-21T12:00:00.000Z","src_zid":"z1","payload_hash":"sha256:01","payload_len":3}`,
		`{"event_id":"a#0","key_expr":"aardwolf/x","ts":"2026-05-21T12:00:00.000Z","src_zid":"z2","payload_hash":"sha256:01","payload_len":3}`,
		`{"event_id":"a#0","key_expr":"aardwolf/x","ts":"2026-05-21T12:00:00.000Z","src_zid":"z1","payload_hash":"sha256:02","payload_len":3}`,
		`{"event_id":"a#0","key_expr":"aardwolf/x","ts":"2026-05-21T12:00:00.000Z","src_zid":"z1","payload_hash":"sha256:01","payload_len":4}`,
	} {
		if mark(other).Fingerprint == base.Fingerprint {
			t.Errorf("a different event has the same fingerprint: %s", other)
		}
	}
	// A time that does not parse stays in the fingerprint.
	if mark(`{"key_expr":"aardwolf/x","ts":"soon"}`).Fingerprint == mark(`{"key_expr":"aardwolf/x","ts":"later"}`).Fingerprint {
		t.Error("unparseable times were dropped from the fingerprint")
	}
}
