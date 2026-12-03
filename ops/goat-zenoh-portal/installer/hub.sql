-- The portal registry's own record of the goatnet's hub at this site (design
-- island-mode-multi-writer.md §5.2), installed into portal_registry by the
-- goat-zenoh-portal-store role as the database superuser, which then writes
-- the one row from goatnet_hub_site and goatnet_hub_epoch.
--
-- The schema, the table and the two reader functions belong to the installer,
-- not to the portal's login: the portal owns the database and its public
-- schema, so this is a schema of its own. No other role reads or writes the
-- table; every role may call the readers, which run as the installer with a
-- fixed search_path. Nothing here is in a replication set: each site keeps
-- its own row. The portal's hub checks (portal_hub_site(), portal_hub_epoch(),
-- schema version 11) read only these functions.
--
-- Idempotent: the installer runs it on every apply.

CREATE SCHEMA IF NOT EXISTS goat_installer;
REVOKE ALL ON SCHEMA goat_installer FROM PUBLIC;
GRANT USAGE ON SCHEMA goat_installer TO PUBLIC;

CREATE TABLE IF NOT EXISTS goat_installer.hub (
  one   boolean PRIMARY KEY DEFAULT true CHECK (one),
  site  text    NOT NULL CHECK (site <> ''),
  epoch text    CHECK (epoch <> '')
);
REVOKE ALL ON goat_installer.hub FROM PUBLIC;

-- The hub's Spock node name, or NULL when the installer names none.
CREATE OR REPLACE FUNCTION goat_installer.hub_site() RETURNS text
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, goat_installer AS $$
  SELECT site FROM goat_installer.hub;
$$;

-- The hub epoch as written, or NULL. The portal decides whether it is long
-- enough to count.
CREATE OR REPLACE FUNCTION goat_installer.hub_epoch() RETURNS text
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, goat_installer AS $$
  SELECT epoch FROM goat_installer.hub;
$$;

REVOKE ALL ON FUNCTION goat_installer.hub_site(), goat_installer.hub_epoch() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION goat_installer.hub_site(), goat_installer.hub_epoch() TO PUBLIC;
