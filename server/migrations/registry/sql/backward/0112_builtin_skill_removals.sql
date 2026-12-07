-- Restore the previous Agent validator: the wrapped tool-only check becomes
-- the public function again, so a baseline reversal can continue to the older
-- release-pinned migrations that are intentionally irreversible. The check
-- constraint depends on the function, so move it out of the way and put the
-- same expression back after the rename.
DO $$
DECLARE expression text;
BEGIN
 SELECT pg_get_constraintdef(oid) INTO expression
 FROM pg_constraint
 WHERE conname = 'registry_agent_config' AND conrelid = 'registry'::regclass;
 IF expression IS NULL THEN
  RAISE EXCEPTION 'registry_agent_config constraint missing';
 END IF;
 ALTER TABLE registry DROP CONSTRAINT registry_agent_config;
 DROP FUNCTION public.aidash_agent_bindings_is_valid(jsonb);
 ALTER FUNCTION public.aidash_agent_before_skill_removals_0112(jsonb)
  RENAME TO aidash_agent_bindings_is_valid;
 EXECUTE 'ALTER TABLE registry ADD CONSTRAINT registry_agent_config ' || expression;
END $$;
