-- Schema version 27: the audit tailer counts a stored audit event once, even
-- when the audit bucket holds it in more than one object
-- (docs/design/portal-vendor-progress.md, "Repeated audit events").
--
-- The tailer adds each publish it reads to vendor_progress.publish_count. The
-- cursor stops it reading one object twice, but the bucket can hold one event
-- in two objects: two writers store the same events for a while during an
-- object-store move, a reader that moves between stores reads both writers'
-- objects, and a return copies whole objects back
-- (docs/operations/object-store-migration.md, "Readers must tolerate duplicate
-- events"). Each of those copies used to count again.
--
-- One row per audit object the tailer applied: the identities of the publishes
-- it counted from that object, packed into marks (24 bytes each: a 16-byte
-- event fingerprint, then the event time in Unix milliseconds, big-endian).
-- The fingerprint hashes every field of the event except event_id, which names
-- the object the event is in, and ts, which two writers can stamp a few
-- milliseconds apart. A publish whose fingerprint matches a mark from another
-- object, with a time within the tailer's tolerance, is the same event and is
-- not counted again. first_ms and last_ms bound the marks' times, so the
-- tailer reads only the rows near the object it applies.
--
-- The tailer deletes a row once its newest mark is older than its window
-- behind the newest event it has applied, so the table holds about one window
-- of objects. It is this site's own state: local (registry.LocalTables), no
-- foreign key, and no replication set carries it.
CREATE TABLE audit_counted_events (
    subscriber_id TEXT COLLATE "C" NOT NULL,
    object_key    TEXT COLLATE "C" NOT NULL,
    first_ms      BIGINT NOT NULL,
    last_ms       BIGINT NOT NULL,
    marks         BYTEA NOT NULL,
    PRIMARY KEY (subscriber_id, object_key)
);

CREATE INDEX audit_counted_events_last_ms_idx ON audit_counted_events (subscriber_id, last_ms);
