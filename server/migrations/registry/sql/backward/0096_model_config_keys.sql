SET LOCAL aidash.scope = 'deployment';
-- Restore the registry_model_config allowlist of 0083_keyless_openai_compatible.
-- Rollback precondition: no model Definition may carry wire_api,
-- reasoning_passback or provider_max_output_tokens. The restored constraint
-- would reject those immutable records, so this read-only guard refuses the
-- rollback instead of leaving rows the constraint no longer accepts.
-- registry forces row-level security (0037), so the owner counts every
-- Tenant's Definitions only inside the Deployment Scope.
DO $$
DECLARE definition_count bigint;
BEGIN
  SELECT count(*) INTO definition_count FROM registry
   WHERE kind = 'model'
     AND metadata->'config' ?| ARRAY['wire_api', 'reasoning_passback', 'provider_max_output_tokens'];
  IF definition_count > 0 THEN
    RAISE EXCEPTION 'registry 0096_model_config_keys cannot be reversed: % Definitions use wire_api, reasoning_passback or provider_max_output_tokens', definition_count
      USING ERRCODE = '55000',
            HINT = 'The restored constraint rejects these immutable records; delete those model Definitions or restore the pre-upgrade database backup instead of reversing this migration.';
  END IF;
END $$;
DO $$
DECLARE definition text; edited text;
BEGIN
  SELECT pg_get_constraintdef(oid) INTO STRICT definition
    FROM pg_constraint WHERE conrelid = 'registry'::regclass AND conname = 'registry_model_config';
  edited := replace(definition, ', ''wire_api''::text, ''reasoning_passback''::text, ''provider_max_output_tokens''::text', '');
  IF edited = definition THEN RAISE EXCEPTION 'Model config rollback allowlist anchor missing: registry_model_config'; END IF;
  ALTER TABLE registry DROP CONSTRAINT registry_model_config;
  EXECUTE format('ALTER TABLE registry ADD CONSTRAINT registry_model_config %s', edited);
END $$;
