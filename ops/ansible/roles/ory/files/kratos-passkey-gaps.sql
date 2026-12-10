-- Active identities that hold no passwordless WebAuthn credential (ADR 1319
-- decision 11): each would be locked out if passwords were turned off now.
-- One line per identity: its id and email trait. Empty output = none.
-- Read by the ory role before it renders the password method off
-- (ory_kratos_password_enabled: false), and by its tests.
SELECT i.id::text || ' ' || coalesce(i.traits ->> 'email', '')
  FROM public.identities i
 WHERE i.state = 'active'
   AND NOT EXISTS (
         SELECT 1
           FROM public.identity_credentials c
           JOIN public.identity_credential_types t ON t.id = c.identity_credential_type_id
          CROSS JOIN LATERAL jsonb_array_elements(
                  CASE WHEN jsonb_typeof(c.config -> 'credentials') = 'array'
                       THEN c.config -> 'credentials' ELSE '[]'::jsonb END) AS cr
          WHERE c.identity_id = i.id
            AND t.name = 'webauthn'
            AND cr ->> 'is_passwordless' = 'true')
 ORDER BY 1;
