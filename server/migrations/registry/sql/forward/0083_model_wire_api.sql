-- DDL exception: retain the current catalog-derived CHECK and extend only its
-- model-key allowlist. All earlier model constraints remain enforced.
DO $$
DECLARE definition text; edited text;
BEGIN
  SELECT pg_get_constraintdef(oid) INTO STRICT definition
    FROM pg_constraint WHERE conrelid = 'registry'::regclass AND conname = 'registry_model_config';
  edited := replace(definition, '''request_estimator''::text',
                    '''request_estimator''::text, ''wire_api''::text');
  IF edited = definition THEN RAISE EXCEPTION 'Wire API allowlist anchor missing: registry_model_config'; END IF;
  ALTER TABLE registry DROP CONSTRAINT registry_model_config;
  EXECUTE format('ALTER TABLE registry ADD CONSTRAINT registry_model_config %s', edited);
END $$;
