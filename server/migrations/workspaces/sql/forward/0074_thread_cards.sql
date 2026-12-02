CREATE FUNCTION assign_thread_card() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE nodes SET last_card_number = last_card_number + 1
    WHERE tenant = NEW.tenant AND name = NEW.node
    RETURNING last_card_number INTO STRICT NEW.card_number;
    RETURN NEW;
END;
$$;
CREATE TRIGGER assign_thread_card BEFORE INSERT ON threads
FOR EACH ROW EXECUTE FUNCTION assign_thread_card();

CREATE FUNCTION close_conducted_thread() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE threads SET closed_at = CURRENT_TIMESTAMP, revision = revision + 1
    WHERE id = NEW.thread_id AND conducted AND closed_at IS NULL AND deleted_at IS NULL;
    RETURN NEW;
END;
$$;
CREATE TRIGGER close_conducted_thread AFTER UPDATE OF status ON tasks
FOR EACH ROW WHEN (NEW.parent_id IS NULL AND NEW.status IN ('COMPLETED', 'CANCELLED', 'ABANDONED')
    AND NEW.status IS DISTINCT FROM OLD.status) EXECUTE FUNCTION close_conducted_thread();
