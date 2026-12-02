-- JSONB data rewrite and Registry write-fence DDL have no typed Reinhardt
-- operation. Every pre-#1210 model carried its administrator cap in
-- config.max_output_tokens; the now-required provider_max_output_tokens
-- replaces it. A provider maximum that #1242 already added wins.
-- Registry rows store no digest over metadata (binding digests are computed
-- on demand), so this rewrite needs no rehash.
SET LOCAL aidash.scope = 'deployment';
ALTER TABLE public.registry DISABLE TRIGGER marketplace_registry_fence;
UPDATE public.registry
   SET metadata = jsonb_set(
       metadata,
       '{config,provider_max_output_tokens}',
       metadata #> '{config,max_output_tokens}',
       true)
 WHERE kind = 'model'
   AND metadata -> 'config' ? 'max_output_tokens'
   AND NOT (metadata -> 'config' ? 'provider_max_output_tokens');
UPDATE public.registry
   SET metadata = jsonb_set(
       metadata,
       '{config}',
       (metadata -> 'config') - 'max_output_tokens')
 WHERE kind = 'model'
   AND metadata -> 'config' ? 'max_output_tokens';
ALTER TABLE public.registry ENABLE TRIGGER marketplace_registry_fence;
