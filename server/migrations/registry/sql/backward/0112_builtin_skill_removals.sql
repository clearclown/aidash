-- Reversal would re-impose the tool-only validator on definitions that remove
-- built-in Skills. Those rows remain valid under the Agent contract.
DO $$
BEGIN
 RAISE EXCEPTION 'registry 0112_builtin_skill_removals cannot be reversed: definitions remove built-in Skills';
END $$;
