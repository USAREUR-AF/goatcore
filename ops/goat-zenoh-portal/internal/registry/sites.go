package registry

// Island mode (ADR 1165 step B): the site this portal runs at, the slot
// ranges each site owns, and the errors a write made at the wrong site or a
// second time returns. Design: docs/design/island-mode-multi-writer.md §3.

import (
	"context"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/jackc/pgx/v5/pgconn"
)

// The SQLSTATEs the schema's functions raise (migrations/0002_multi_writer.sql).
const (
	sqlstateNotOwnerSite = "GP001"
	sqlstateAlreadyDone  = "GP002"
	sqlstateStale        = "GP003"
	sqlstateNoData       = "P0002"
)

// ErrNotOwnerSite is a write refused because another site owns the record.
// The wrapped message names the owning site and this site; the change is
// made at the owning site.
var ErrNotOwnerSite = errors.New("another site owns this record")

// ErrAlreadyDone is a one-time action (a decision on a request, a credential
// collection) that was already taken.
var ErrAlreadyDone = errors.New("already done once")

type siteError struct {
	sentinel error
	msg      string
}

func (e siteError) Error() string        { return e.msg }
func (e siteError) Unwrap() error        { return e.sentinel }
func (e siteError) Is(target error) bool { return target == e.sentinel }

// mapSiteError turns the schema functions' SQLSTATEs into the registry's
// errors: GP001 is ErrNotOwnerSite, GP002 ErrAlreadyDone, GP003
// ErrStaleGeneration, P0002 ErrNotFound.
// Any other error is returned unchanged.
func mapSiteError(err error) error {
	var pgErr *pgconn.PgError
	if !errors.As(err, &pgErr) {
		return err
	}
	msg := pgErr.Message
	if pgErr.Hint != "" {
		msg += "; " + pgErr.Hint
	}
	switch pgErr.Code {
	case sqlstateNotOwnerSite:
		return siteError{sentinel: ErrNotOwnerSite, msg: msg}
	case sqlstateAlreadyDone:
		return siteError{sentinel: ErrAlreadyDone, msg: msg}
	case sqlstateStale:
		return siteError{sentinel: ErrStaleGeneration, msg: msg}
	case sqlstateNoData:
		return siteError{sentinel: ErrNotFound, msg: msg}
	}
	return err
}

// SetSite records the name of the site this portal runs at (design §9.1 P5),
// read from GOAT_SITE at start. The name is local to this site's database.
// An empty name is a portal at one site only: every owner check passes.
func (r *Registry) SetSite(ctx context.Context, site string) error {
	site = strings.TrimSpace(site)
	_, err := r.db.ExecContext(ctx,
		`INSERT INTO portal_site (singleton, site, set_at) VALUES (true, $1, $2)
		 ON CONFLICT (singleton) DO UPDATE SET site = EXCLUDED.site, set_at = EXCLUDED.set_at
		 WHERE portal_site.site IS DISTINCT FROM EXCLUDED.site`,
		site, time.Now().Unix())
	if err != nil {
		return fmt.Errorf("record site name: %w", err)
	}
	return nil
}

// Site returns the site name SetSite recorded, or "" for a single-site portal.
func (r *Registry) Site(ctx context.Context) (string, error) {
	var s string
	err := r.reader().GetContext(ctx, &s, `SELECT portal_site()`)
	return s, err
}

// SlotRange is one site's share of the slot pool: idx lo to hi, inclusive.
type SlotRange struct {
	Site string `db:"site" json:"site"`
	Lo   int64  `db:"lo"   json:"lo"`
	Hi   int64  `db:"hi"   json:"hi"`
}

// ParseSlotRanges reads PORTAL_SLOT_RANGES: comma-separated site:lo-hi, for
// example "site_a:0-499,site_b:500-999". Empty is no ranges.
func ParseSlotRanges(s string) ([]SlotRange, error) {
	var out []SlotRange
	for _, part := range strings.Split(s, ",") {
		part = strings.TrimSpace(part)
		if part == "" {
			continue
		}
		site, span, ok := strings.Cut(part, ":")
		lo, hi, ok2 := strings.Cut(span, "-")
		var r SlotRange
		if ok && ok2 {
			r.Site = strings.TrimSpace(site)
			_, err1 := fmt.Sscanf(strings.TrimSpace(lo), "%d", &r.Lo)
			_, err2 := fmt.Sscanf(strings.TrimSpace(hi), "%d", &r.Hi)
			ok = err1 == nil && err2 == nil && r.Site != "" && r.Lo >= 0 && r.Hi >= r.Lo
		}
		if !ok || !ok2 {
			return nil, fmt.Errorf("slot range %q: want site:lo-hi with 0 <= lo <= hi", part)
		}
		out = append(out, r)
	}
	for i := range out {
		for j := i + 1; j < len(out); j++ {
			if out[i].Lo <= out[j].Hi && out[j].Lo <= out[i].Hi {
				return nil, fmt.Errorf("slot ranges %s:%d-%d and %s:%d-%d overlap",
					out[i].Site, out[i].Lo, out[i].Hi, out[j].Site, out[j].Lo, out[j].Hi)
			}
		}
	}
	return out, nil
}

// EnsureSlotRanges adds every declared range the registry does not hold yet.
// It never removes or narrows one: every site starts with the same declared
// list, so the rows are the same everywhere, and taking a range away from a
// site is a change made at the hub after heal (design §3, class 5).
func (r *Registry) EnsureSlotRanges(ctx context.Context, ranges []SlotRange) error {
	for _, sr := range ranges {
		if _, err := r.db.ExecContext(ctx,
			`INSERT INTO slot_ranges (site, lo, hi) VALUES ($1, $2, $3) ON CONFLICT (site, lo) DO NOTHING`,
			sr.Site, sr.Lo, sr.Hi); err != nil {
			return fmt.Errorf("slot range %s:%d-%d: %w", sr.Site, sr.Lo, sr.Hi, err)
		}
	}
	return nil
}

// SlotRanges lists the declared ranges.
func (r *Registry) SlotRanges(ctx context.Context) ([]SlotRange, error) {
	out := []SlotRange{}
	err := r.reader().SelectContext(ctx, &out, `SELECT site, lo, hi FROM slot_ranges ORDER BY lo, site`)
	return out, err
}

// RequireSlotOwner returns ErrNotOwnerSite when another site's range holds
// the slot, and ErrNotFound for an unknown slot.
func (r *Registry) RequireSlotOwner(ctx context.Context, slotID string) error {
	_, err := r.db.ExecContext(ctx, `SELECT portal_require_slot_owner($1)`, slotID)
	return mapSiteError(err)
}

// ValueCollision is one entry of the resolution queue (design §4): a value
// two sites created while cut off, or an invariant across rows broken by
// writes at two sites.
type ValueCollision struct {
	Kind         string     `db:"kind"          json:"kind"`
	Table        string     `db:"table_name"    json:"table"`
	Value        string     `db:"value"         json:"value"`
	Detail       string     `db:"detail"        json:"detail"`
	RemoteOrigin string     `db:"remote_origin" json:"remote_origin,omitempty"`
	LoggedAt     *time.Time `db:"logged_at"     json:"logged_at,omitempty"`
}

// ValueCollisions lists the resolution queue as this site sees it.
func (r *Registry) ValueCollisions(ctx context.Context) ([]ValueCollision, error) {
	out := []ValueCollision{}
	err := r.reader().SelectContext(ctx, &out,
		`SELECT kind, table_name, coalesce(value, '') AS value, coalesce(detail, '') AS detail,
		        coalesce(remote_origin, '') AS remote_origin, logged_at
		   FROM value_collisions ORDER BY table_name, value`)
	return out, err
}
