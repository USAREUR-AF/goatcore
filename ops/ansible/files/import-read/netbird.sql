-- goatbuilder import: the hub's copy of each mesh peer in the extract
-- (docs/design/phoenix-import.md §5): present or not, its WireGuard public
-- key, and every revocation kind standing for it other than the import's own
-- (netbird.rebuild_hold). Named columns only. Without the revocation guard
-- here, "standing" is null and the check reads unrecorded.
-- psql variable: ids, a JSON array of the extract's peer ids.
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
SELECT to_regprocedure('public.goat_revoked(text,text)') IS NOT NULL AS ir_guard \gset
\if :ir_guard
SELECT coalesce(jsonb_agg(jsonb_build_object(
         'id', w.id,
         'present', p.id IS NOT NULL,
         'key', p.key,
         'standing', coalesce((SELECT jsonb_agg(DISTINCT r.kind ORDER BY r.kind)
                                 FROM public.goat_revocations r
                                WHERE (r.subject_id = w.id OR left(r.subject_id, length(w.id) + 1) = w.id || '/')
                                  AND r.kind <> 'netbird.rebuild_hold'
                                  AND r.action = 'revoke'
                                  AND public.goat_revoked(r.kind, r.subject_id)), '[]'::jsonb)
       ) ORDER BY w.id), '[]'::jsonb)
  FROM jsonb_array_elements_text(:'ids'::jsonb) AS w(id)
  LEFT JOIN public.peers p ON p.id = w.id;
\else
SELECT coalesce(jsonb_agg(jsonb_build_object('id', w.id, 'present', p.id IS NOT NULL, 'key', p.key, 'standing', NULL)
                ORDER BY w.id), '[]'::jsonb)
  FROM jsonb_array_elements_text(:'ids'::jsonb) AS w(id)
  LEFT JOIN public.peers p ON p.id = w.id;
\endif
COMMIT;
