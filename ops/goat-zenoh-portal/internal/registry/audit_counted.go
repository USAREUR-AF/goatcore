package registry

import (
	"context"
	"encoding/binary"
	"fmt"
	"sort"
	"time"

	"github.com/jmoiron/sqlx"
)

// The audit bucket can hold one event in more than one object: two writers
// store the same events while an object store is being replaced, a reader that
// moves between stores reads both writers' objects, and a return to the old
// store copies whole objects back (docs/operations/object-store-migration.md).
// The cursor keeps the tailer from reading one object twice; it cannot see that
// two objects hold the same event. ApplyAuditObject does, from the marks the
// tailer passes for each publish it counts, and keeps the marks of the events
// it counted in audit_counted_events (schema version 28) for a window.

// AuditEventMark identifies one publish an audit object carried. Fingerprint
// hashes every field of the event except the two that differ between copies of
// one event: event_id, which names the object the copy is in, and ts, which two
// writers can stamp a few milliseconds apart. AtMillis is the event time in
// Unix milliseconds.
type AuditEventMark struct {
	Fingerprint [16]byte
	AtMillis    int64
}

// markSize is one mark packed: the fingerprint, then the time, big-endian.
const markSize = 16 + 8

// Defaults for AuditDuplicates. Neither belongs to a deployment.
const (
	// DefaultAuditDuplicateWindow keeps the marks of the last hour of events.
	// The copies an object-store move makes are minutes apart in event time
	// (about one batch interval, compared over a 190-second margin), so an hour
	// is far wider than they need and keeps the table small. An operator who
	// clears the tailer's cursor re-reads the bucket: events within the window
	// are not counted again, older ones are.
	DefaultAuditDuplicateWindow = time.Hour
	// DefaultAuditDuplicateTolerance is how far apart two copies' times may
	// be. A writer stamps an event that has no time of its own when it receives
	// it, so two writers' copies of one event can differ by a millisecond or two
	// (7 in 100 events in a lab run). The object-store comparison allows 2
	// seconds, which is safe for a comparison that only decides what to copy.
	// For a count it is not: two real publishes with the same key and payload
	// one second apart would merge at each object boundary. 100 ms is fifty
	// times the measured skew and merges real publishes only when one publisher
	// repeats the same payload on one key more than ten times a second.
	DefaultAuditDuplicateTolerance = 100 * time.Millisecond
)

// AuditDuplicates sets how ApplyAuditObject recognizes a publish it has
// already counted. The zero value takes the defaults.
type AuditDuplicates struct {
	// Window is how long, behind the newest event the tailer has applied, the
	// marks of a counted event are kept.
	Window time.Duration
	// Tolerance is how far apart two copies of one event may be in time.
	Tolerance time.Duration
	// Now caps the newest event time the window is measured from, so an event
	// stamped in the future cannot prune the table. Zero means time.Now().
	Now time.Time
}

func (d AuditDuplicates) withDefaults() AuditDuplicates {
	if d.Window <= 0 {
		d.Window = DefaultAuditDuplicateWindow
	}
	if d.Tolerance < 0 {
		d.Tolerance = 0
	}
	if d.Tolerance == 0 {
		d.Tolerance = DefaultAuditDuplicateTolerance
	}
	if d.Now.IsZero() {
		d.Now = time.Now()
	}
	return d
}

func packMarks(marks []AuditEventMark) []byte {
	out := make([]byte, 0, len(marks)*markSize)
	for _, m := range marks {
		out = append(out, m.Fingerprint[:]...)
		out = binary.BigEndian.AppendUint64(out, uint64(m.AtMillis))
	}
	return out
}

func unpackMarks(b []byte) ([]AuditEventMark, error) {
	if len(b)%markSize != 0 {
		return nil, fmt.Errorf("audit_counted_events: marks of %d bytes are not whole %d-byte marks", len(b), markSize)
	}
	out := make([]AuditEventMark, 0, len(b)/markSize)
	for i := 0; i < len(b); i += markSize {
		var m AuditEventMark
		copy(m.Fingerprint[:], b[i:i+16])
		m.AtMillis = int64(binary.BigEndian.Uint64(b[i+16 : i+markSize]))
		out = append(out, m)
	}
	return out, nil
}

// matchCounted reports, for each of marks, whether it is a copy of one of
// counted: the same fingerprint and a time no more than tol milliseconds
// apart. Each counted mark matches at most one of marks, and the closest times
// match first, so where an object holds both a copy and a real repeat a little
// later, the copy takes the counted mark and the repeat counts. Two marks of
// one object never match each other: one writer stores an event once, so two
// equal events in one object are two publishes.
func matchCounted(marks, counted []AuditEventMark, tol int64) []bool {
	matched := make([]bool, len(marks))
	if len(marks) == 0 || len(counted) == 0 {
		return matched
	}
	held := make(map[[16]byte][]int, len(counted))
	for j, c := range counted {
		held[c.Fingerprint] = append(held[c.Fingerprint], j)
	}
	type pair struct {
		gap  int64
		i, j int
	}
	var pairs []pair
	for i, m := range marks {
		for _, j := range held[m.Fingerprint] {
			gap := m.AtMillis - counted[j].AtMillis
			if gap < 0 {
				gap = -gap
			}
			if gap <= tol {
				pairs = append(pairs, pair{gap, i, j})
			}
		}
	}
	sort.Slice(pairs, func(a, b int) bool {
		if pairs[a].gap != pairs[b].gap {
			return pairs[a].gap < pairs[b].gap
		}
		if pairs[a].i != pairs[b].i {
			return pairs[a].i < pairs[b].i
		}
		return pairs[a].j < pairs[b].j
	})
	used := make([]bool, len(counted))
	for _, p := range pairs {
		if matched[p.i] || used[p.j] {
			continue
		}
		matched[p.i] = true
		used[p.j] = true
	}
	return matched
}

// countOnce returns updates with each PublishDelta reduced by the publishes
// whose marks match an event already counted, and records the marks of the
// rest under objectKey. It then deletes the rows whose newest mark is older
// than the window behind this object's newest event (capped at d.Now). It runs
// inside ApplyAuditObject's transaction, so a failed object records nothing.
func countOnce(ctx context.Context, tx *sqlx.Tx, subscriberID, objectKey string, updates []AuditProgressUpdate, d AuditDuplicates) ([]AuditProgressUpdate, error) {
	out := make([]AuditProgressUpdate, len(updates))
	copy(out, updates)
	var (
		all       []AuditEventMark
		owner     []int // index in out of each mark in all
		lo, hi    int64
		haveRange bool
	)
	for ui, u := range out {
		for _, m := range u.Marks {
			all = append(all, m)
			owner = append(owner, ui)
			if !haveRange || m.AtMillis < lo {
				lo = m.AtMillis
			}
			if !haveRange || m.AtMillis > hi {
				hi = m.AtMillis
			}
			haveRange = true
		}
	}
	if !haveRange {
		return out, nil
	}
	tol := d.Tolerance.Milliseconds()
	var stored [][]byte
	if err := tx.SelectContext(ctx, &stored, `
		SELECT marks FROM audit_counted_events
		 WHERE subscriber_id = $1 AND last_ms >= $2 AND first_ms <= $3`,
		subscriberID, lo-tol, hi+tol); err != nil {
		return nil, fmt.Errorf("read counted audit events: %w", err)
	}
	var counted []AuditEventMark
	for _, b := range stored {
		ms, err := unpackMarks(b)
		if err != nil {
			return nil, err
		}
		counted = append(counted, ms...)
	}
	matched := matchCounted(all, counted, tol)
	var fresh []AuditEventMark
	first, last := int64(0), int64(0)
	for k, m := range all {
		if matched[k] {
			if out[owner[k]].PublishDelta > 0 {
				out[owner[k]].PublishDelta--
			}
			continue
		}
		if len(fresh) == 0 || m.AtMillis < first {
			first = m.AtMillis
		}
		if len(fresh) == 0 || m.AtMillis > last {
			last = m.AtMillis
		}
		fresh = append(fresh, m)
	}
	if len(fresh) > 0 {
		// A key applied a second time (the cursor was cleared) adds only the
		// marks it did not match, to the row it already has.
		if _, err := tx.ExecContext(ctx, `
			INSERT INTO audit_counted_events (subscriber_id, object_key, first_ms, last_ms, marks)
			VALUES ($1, $2, $3, $4, $5)
			ON CONFLICT (subscriber_id, object_key) DO UPDATE SET
				first_ms = LEAST(audit_counted_events.first_ms, excluded.first_ms),
				last_ms = GREATEST(audit_counted_events.last_ms, excluded.last_ms),
				marks = audit_counted_events.marks || excluded.marks
		`, subscriberID, objectKey, first, last, packMarks(fresh)); err != nil {
			return nil, fmt.Errorf("record counted audit events: %w", err)
		}
	}
	newest := hi
	if ceiling := d.Now.UnixMilli(); newest > ceiling {
		newest = ceiling
	}
	if _, err := tx.ExecContext(ctx, `
		DELETE FROM audit_counted_events WHERE subscriber_id = $1 AND last_ms < $2`,
		subscriberID, newest-d.Window.Milliseconds()); err != nil {
		return nil, fmt.Errorf("prune counted audit events: %w", err)
	}
	return out, nil
}
