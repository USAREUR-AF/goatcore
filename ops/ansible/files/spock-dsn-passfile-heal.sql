-- SPDX-License-Identifier: Apache-2.0
--
-- spock-dsn-passfile-heal.sql: rewrite every Spock interface DSN stored in this
-- database so the replicator authenticates from its password file. Removes
-- password=, and adds passfile= and require_auth= where they are missing.
-- Prints the number of rows it changed.
--
-- psql variables: passfile (absolute path of the password file inside the
-- Postgres container), require_auth (the one authentication method libpq may
-- accept). A DSN with require_auth=none signs in with its client certificate
-- only (a same-site DSN at the server's step 4): it gets no passfile=. Run by spock-mesh-peering and ory-narrow-repset
-- (ops/ansible/tasks/spock-dsn-passfile-heal.yml) and by
-- ops/postgres/spock/tests/dsn-passfile/run.sh.
--
-- spock.node_interface holds the DSN of every node this database knows: its own
-- and each provider it subscribes to. Running apply workers keep their current
-- connection; a worker reads the new DSN when it next connects.

WITH healed AS (
  UPDATE spock.node_interface
  SET if_dsn =
        btrim(regexp_replace(if_dsn, '\s*password=(''([^''\\]|\\.)*''|\S+)', '', 'g'), E' \t\n')
        || CASE WHEN if_dsn ~ '(^|\s)passfile=' OR if_dsn ~ '(^|\s)require_auth=none(\s|$)' THEN ''
                ELSE ' passfile=' || :'passfile' END
        || CASE WHEN if_dsn ~ '(^|\s)require_auth=' THEN '' ELSE ' require_auth=' || :'require_auth' END
  WHERE if_dsn ~ '(^|\s)password='
     OR (if_dsn !~ '(^|\s)passfile=' AND if_dsn !~ '(^|\s)require_auth=none(\s|$)')
     OR if_dsn !~ '(^|\s)require_auth='
  RETURNING if_id
)
SELECT count(*) FROM healed;
