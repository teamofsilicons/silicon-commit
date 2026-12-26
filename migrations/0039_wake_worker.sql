-- The worker sleeps while there is nothing to send. Adding a webhook event or an email wakes it when the
-- transaction is committed, and commit.next_delivery_in tells it when the next one that has to wait is due.

CREATE FUNCTION commit_private.wake_worker() RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
 PERFORM pg_notify('commit_worker', '');
 RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION commit_private.wake_worker() FROM PUBLIC;

CREATE TRIGGER outbox_events_wake_worker AFTER INSERT ON commit.outbox_events
 FOR EACH STATEMENT EXECUTE FUNCTION commit_private.wake_worker();
CREATE TRIGGER email_jobs_wake_worker AFTER INSERT ON commit.email_jobs
 FOR EACH STATEMENT EXECUTE FUNCTION commit_private.wake_worker();

-- Seconds until the first waiting webhook or email may be sent, or until the first lease of a worker that
-- disappeared ends. Negative when something is due, null when nothing waits. Unlinked recipients are left out,
-- as they are when the worker takes its work.
CREATE FUNCTION commit.next_delivery_in() RETURNS double precision
LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $$
 SELECT extract(epoch FROM min(due) - clock_timestamp())::double precision
   FROM (SELECT min(event.available_at) AS due FROM commit.outbox_events AS event
          WHERE event.status = 'pending'
            AND NOT EXISTS (SELECT 1 FROM commit.accounts AS recipient
                             WHERE recipient.uuid = event.recipient_silicon_account AND recipient.status = 'unlinked')
         UNION ALL
         SELECT min(event.lease_expires_at) FROM commit.outbox_events AS event WHERE event.status = 'in_flight'
         UNION ALL
         SELECT min(job.next_attempt_at) FROM commit.email_jobs AS job
          WHERE job.status = 'pending'
            AND NOT EXISTS (SELECT 1 FROM commit.accounts AS recipient
                             WHERE recipient.uuid = job.account AND recipient.status = 'unlinked')) AS waiting
$$;
REVOKE ALL ON FUNCTION commit.next_delivery_in() FROM PUBLIC;
