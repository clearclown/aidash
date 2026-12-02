DROP TRIGGER artifacts_release_retention ON public.artifacts;
DROP FUNCTION public.aidash_release_artifact_retention();
DROP TRIGGER atomic_write_guard ON public.artifacts;
DROP POLICY tenant_isolation ON public.artifacts;
ALTER TABLE public.artifacts NO FORCE ROW LEVEL SECURITY;
ALTER TABLE public.artifacts DISABLE ROW LEVEL SECURITY;
