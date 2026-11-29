-- Definitions are immutable. Refuse rollback while any model uses the newly
-- admitted key rather than discarding its declared protocol.
DO $$
DECLARE definition text; edited text;
BEGIN
  IF EXISTS (SELECT 1 FROM registry WHERE kind = 'model' AND metadata->'config' ? 'wire_api') THEN
    RAISE EXCEPTION 'registry 0083_model_wire_api cannot be reversed: Definitions use wire_api'
      USING ERRCODE = '55000',
            HINT = 'Remove those immutable model Definitions or restore the pre-upgrade database backup.';
  END IF;
  SELECT pg_get_constraintdef(oid) INTO STRICT definition
    FROM pg_constraint WHERE conrelid = 'registry'::regclass AND conname = 'registry_model_config';
  edited := replace(definition, '''request_estimator''::text, ''wire_api''::text',
                    '''request_estimator''::text');
  IF edited = definition THEN RAISE EXCEPTION 'Wire API rollback allowlist anchor missing: registry_model_config'; END IF;
  ALTER TABLE registry DROP CONSTRAINT registry_model_config;
  EXECUTE format('ALTER TABLE registry ADD CONSTRAINT registry_model_config %s', edited);
END $$;
