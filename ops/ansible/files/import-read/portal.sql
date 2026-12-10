-- goatbuilder import: the hub's copy of each portal slot in the extract
-- (docs/design/phoenix-import.md §5): present and assigned or not, revoked or
-- not, and the serial of its current leaf. Named columns only.
-- psql variables: schema (the portal registry's), ids, a JSON array of the
-- extract's slot ids.
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
SELECT coalesce(jsonb_agg(jsonb_build_object(
         'id', w.id,
         'present', s.slot_id IS NOT NULL AND s.assigned_to IS NOT NULL,
         'revoked', s.revoked_at IS NOT NULL,
         'serial', (SELECT l.serial FROM :"schema".slot_leaves l
                     WHERE l.slot_id = w.id AND l.superseded_at IS NULL
                     ORDER BY l.generation DESC LIMIT 1)
       ) ORDER BY w.id), '[]'::jsonb)
  FROM jsonb_array_elements_text(:'ids'::jsonb) AS w(id)
  LEFT JOIN :"schema".slots s ON s.slot_id = w.id;
COMMIT;
