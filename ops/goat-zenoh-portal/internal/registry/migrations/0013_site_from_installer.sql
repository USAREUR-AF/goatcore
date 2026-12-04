-- Schema version 13: this site's name is the one the installer records at
-- this site (installer/hub.sql, goat_installer.site, written from
-- goatnet_site by the goat-zenoh-portal-store role), when it records one.
-- Every owner, range and hub check reads the site through portal_site(), so a
-- write of another name to the portal's own row (portal_site) changes none of
-- them. A database the installer recorded no name for reads its own row, as
-- before.

-- The installer's name for this site, or NULL: read only from the installer's
-- own reader (portal_hub_reader_is_installed, schema version 11).
CREATE FUNCTION portal_installer_site() RETURNS text
LANGUAGE plpgsql STABLE AS $$
BEGIN
  IF NOT portal_hub_reader_is_installed('goat_installer.site_name()') THEN
    RETURN NULL;
  END IF;
  RETURN nullif(goat_installer.site_name(), '');
END $$;

CREATE OR REPLACE FUNCTION portal_site() RETURNS text
LANGUAGE sql STABLE AS $$
  SELECT coalesce(portal_installer_site(), (SELECT site FROM portal_site), '')
$$;

-- Each function above resolves every name through pg_catalog, the registry's
-- schema and then pg_temp, whatever search_path the caller has.
DO $$
DECLARE f text;
BEGIN
  FOREACH f IN ARRAY ARRAY['portal_installer_site()', 'portal_site()'] LOOP
    EXECUTE format('ALTER FUNCTION %s SET search_path = pg_catalog, %I, pg_temp', f, current_schema());
  END LOOP;
END $$;
