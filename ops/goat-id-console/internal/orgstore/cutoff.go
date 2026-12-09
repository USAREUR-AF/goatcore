package orgstore

import (
	"context"
	"fmt"
)

// cutOffSQL is migration version 5, applied only by a store opened with a
// site (rule X12, inventory C35). It adds orgs_subscriptions_not_replicating(),
// the number of this database's Spock subscriptions whose status is not
// replicating, and 0 where Spock is not installed. Version 6
// (cutOffTablesSQL) replaces it.
//
// A merge rewrites many rows at once: the loser's status, its aliases, its
// parent edge and its children's edges. Made at two sites cut off from each
// other (X into Y at A, Y into X at B) the merges leave a loop of absorbed
// orgs that no row-by-row resolution undoes. A merge resolves a class 4
// collision, which exists only after heal, so a cut-off site gives up nothing
// it needs by refusing one: merge and unmerge are the one org write a site
// does not make while any subscription of the org registry is not replicating.
const cutOffSQL = `
CREATE OR REPLACE FUNCTION orgs_subscriptions_not_replicating() RETURNS bigint
LANGUAGE plpgsql STABLE AS $$
DECLARE n bigint;
BEGIN
  IF to_regclass('spock.subscription') IS NULL THEN
    RETURN 0;
  END IF;
  EXECUTE $q$SELECT count(*) FROM spock.sub_show_status() WHERE status <> 'replicating'$q$ INTO n;
  RETURN n;
END $$;
`

// cutOffTablesSQL is migration version 6. It replaces
// orgs_subscriptions_not_replicating() with one that reads Spock's tables and
// calls no spock function, so the ID console's login holds no EXECUTE on any
// spock routine (least privilege; id-admin-console-store, spock-access, gives
// it SELECT on spock.local_node, spock.subscription and
// spock.local_sync_status). It gives the answer spock.sub_show_status() gives:
// the subscriptions of this database's Spock node whose status is not
// replicating. A subscription replicates while its apply worker runs and its
// own sync status (the row with no schema and table) is 'r'; otherwise it is
// initializing, disabled or down. It returns 0 where the spock extension is
// not installed, and 0 where it is installed and this database is not yet a
// Spock node (spock.local_node is empty): a database with no node has no
// subscriptions, so none of them is not replicating.
const cutOffTablesSQL = `
CREATE OR REPLACE FUNCTION orgs_subscriptions_not_replicating() RETURNS bigint
LANGUAGE plpgsql STABLE AS $$
DECLARE n bigint;
BEGIN
  IF to_regclass('spock.subscription') IS NULL OR to_regclass('spock.local_node') IS NULL
     OR to_regclass('spock.local_sync_status') IS NULL THEN
    RETURN 0;
  END IF;
  EXECUTE $q$SELECT count(*) FROM spock.local_node$q$ INTO n;
  IF n = 0 THEN
    RETURN 0;
  END IF;
  -- A subscription of this node replicates when its own sync status is 'r'
  -- and its apply worker runs. An apply worker is the session in this
  -- database whose application_name is 'spock apply <dboid>:<subid>' and whose
  -- role is the bootstrap superuser (oid 10): Spock starts its workers as it.
  -- backend_type is not readable by the console's login.
  EXECUTE $q$
    SELECT count(*) FROM spock.subscription s
      JOIN spock.local_node l ON l.node_id = s.sub_target
     WHERE NOT EXISTS (SELECT 1 FROM spock.local_sync_status y
                        WHERE y.sync_subid = s.sub_id AND y.sync_nspname IS NULL AND y.sync_relname IS NULL
                          AND y.sync_status = 'r')
        OR NOT EXISTS (SELECT 1 FROM pg_catalog.pg_stat_activity a
                        WHERE a.datid = (SELECT d.oid FROM pg_catalog.pg_database d
                                          WHERE d.datname = pg_catalog.current_database())
                          AND a.usesysid = 10
                          AND a.application_name = pg_catalog.format('spock apply %s:%s', a.datid, s.sub_id))$q$ INTO n;
  RETURN n;
END $$;
`

// refuseWhileCutOff refuses a merge or unmerge at a site whose org registry is
// not replicating with every peer. A single-site store has no peers.
func (s *Store) refuseWhileCutOff(ctx context.Context, what string) error {
	if s.site.SingleSite() {
		return nil
	}
	var n int64
	if err := s.db.GetContext(ctx, &n, `SELECT orgs_subscriptions_not_replicating()`); err != nil {
		return fmt.Errorf("org %s: read replication status: %w", what, err)
	}
	if n > 0 {
		return fmt.Errorf("%w: org %s is refused while this site's org registry is not replicating with every other site (%d subscription(s) not replicating); retry once the sites are joined again", ErrCutOff, what, n)
	}
	return nil
}
