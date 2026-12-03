-- Schema version 11: the hub and the hub epoch are read only from the record
-- the installer keeps at this site (design island-mode-multi-writer.md §5.2).
--
-- The goat-zenoh-portal-store role installs ops/goat-zenoh-portal/installer/hub.sql
-- into this database as the database superuser and writes its one row from
-- goatnet_hub_site and goatnet_hub_epoch. That record is in its own schema,
-- goat_installer, which the installer owns: no other role reads or writes the
-- table, and every role may call its two readers. The functions below read
-- only those readers. No setting of a session, a role or the database
-- changes them. Where the installer has not run, no hub is named: a portal
-- with a site then does not start (Registry.RequireHub), and every hub-only
-- write is refused.
--
-- Every site reaches this version before the registry joins a replication set
-- (spock_mesh_schema_floor).

CREATE OR REPLACE FUNCTION portal_hub_site() RETURNS text
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, public AS $$
BEGIN
  IF to_regprocedure('goat_installer.hub_site()') IS NULL THEN
    RETURN NULL;
  END IF;
  RETURN nullif(goat_installer.hub_site(), '');
END $$;

-- The epoch counts only when it is at least 128 bits of hex (a uuid, or
-- `openssl rand -hex 16` or longer; dashes allowed); anything shorter is unset.
CREATE OR REPLACE FUNCTION portal_hub_epoch() RETURNS text
LANGUAGE plpgsql STABLE SET search_path = pg_catalog, public AS $$
DECLARE e text;
BEGIN
  IF to_regprocedure('goat_installer.hub_epoch()') IS NULL THEN
    RETURN NULL;
  END IF;
  e := nullif(goat_installer.hub_epoch(), '');
  IF length(replace(e, '-', '')) >= 32 AND replace(e, '-', '') ~ '^[0-9a-fA-F]+$' THEN
    RETURN e;
  END IF;
  RETURN NULL;
END $$;
