package sqlstore

import "github.com/krimvp/comitia/internal/model"

func (*sqlStore) SupportsMessageQueries() bool { return true }

func (*sqlStore) SupportsMessageReadOptions() bool { return true }

// The message log's migration pieces live here, not in messages.go, which the
// legacy-writer test replaces with a frozen older copy.

// Default reads skip hidden messages (renewed task events) by probing this
// projection instead of decoding envelopes. The trigger also covers rows
// written by older binaries.
const messageHiddenSchema = `
CREATE TABLE IF NOT EXISTS message_hidden (message_id TEXT PRIMARY KEY REFERENCES messages(id)) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS comitia_message_hidden_insert AFTER INSERT ON message_envelopes WHEN json_extract(NEW.envelope,'$.schema')='` + model.TaskEventSchema + `' AND json_extract(NEW.envelope,'$.payload.kind')='renewed' BEGIN
 INSERT OR IGNORE INTO message_hidden VALUES(NEW.message_id);
END;
`

// Messages written by older binaries lack a dedupe scope; the trigger queues
// every insert and the scope insert clears it, so messageRepair sees only those.
const messageRepairQueue = `CREATE TABLE IF NOT EXISTS comitia_message_repairs (message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE);
`

const messageRepairTriggers = `CREATE TRIGGER IF NOT EXISTS comitia_message_repair_enqueue AFTER INSERT ON messages BEGIN
 INSERT OR IGNORE INTO comitia_message_repairs VALUES(NEW.id);
END;
CREATE TRIGGER IF NOT EXISTS comitia_message_repair_complete AFTER INSERT ON message_dedupe_scopes BEGIN
 DELETE FROM comitia_message_repairs WHERE message_id=NEW.message_id;
END;
`

var messageBackfills = []backfill{{
	sql: `INSERT OR REPLACE INTO message_filters SELECT m.id,m.context_id,m.seq,COALESCE(json_extract(e.envelope,'$.schema'),''),COALESCE(json_extract(e.envelope,'$.task_id'),''),COALESCE(i.instance_id,'') FROM messages m LEFT JOIN message_envelopes e ON e.message_id=m.id LEFT JOIN message_instances i ON i.message_id=m.id;
DELETE FROM message_recipients;
INSERT INTO message_recipients SELECT m.id,m.context_id,m.seq,'broadcast','' FROM messages m LEFT JOIN message_envelopes e ON e.message_id=m.id WHERE COALESCE(json_array_length(e.envelope,'$.recipient_instances'),0)=0 AND COALESCE(json_array_length(e.envelope,'$.recipient_session_ids'),0)=0;
INSERT INTO message_recipients SELECT DISTINCT m.id,m.context_id,m.seq,'session',j.value FROM messages m JOIN message_envelopes e ON e.message_id=m.id JOIN json_each(e.envelope,'$.recipient_session_ids') j WHERE COALESCE(json_array_length(e.envelope,'$.recipient_instances'),0)=0;
INSERT INTO message_recipients SELECT DISTINCT m.id,m.context_id,m.seq,'instance',j.value FROM messages m JOIN message_envelopes e ON e.message_id=m.id JOIN json_each(e.envelope,'$.recipient_instances') j;
INSERT OR REPLACE INTO message_replies SELECT m.id,m.context_id,m.seq,json_extract(e.envelope,'$.reply_to') FROM messages m JOIN message_envelopes e ON e.message_id=m.id WHERE COALESCE(json_extract(e.envelope,'$.reply_to'),'')<>'';`,
	objects: []string{"message_filters", "message_recipients", "message_replies", "comitia_message_filter_insert", "comitia_message_envelope_filter_insert", "comitia_message_instance_filter_insert", "comitia_message_reply_insert"},
	legacy:  []string{"5ec98994f50ff38965b9c72bfd246d6ce82d7ef983848af2ff4333939a79b7ff"},
}, {
	// Reads the schema projection, so it follows the projection backfill.
	sql:     `INSERT OR IGNORE INTO message_hidden SELECT e.message_id FROM message_filters p CROSS JOIN message_envelopes e ON e.message_id=p.message_id WHERE p.schema='` + model.TaskEventSchema + `' AND json_extract(e.envelope,'$.payload.kind')='renewed';`,
	objects: []string{"message_hidden", "comitia_message_hidden_insert"},
	legacy:  []string{"6e32fdc0a8a0d937e058f0083ce1dfcec923285191f618f4c2a0833cc7db16d0"},
}, {
	// Queue history that no trigger saw; messageRepair drains it.
	sql:     `INSERT OR IGNORE INTO comitia_message_repairs SELECT m.id FROM messages m WHERE NOT EXISTS (SELECT 1 FROM message_dedupe_scopes d WHERE d.message_id=m.id);`,
	objects: []string{"message_dedupe_scopes", "comitia_message_repairs", "comitia_message_repair_enqueue"},
	legacy:  []string{"4f9ba9faf491ff72bd4193a88a787173f95c5652279f5c7309072d542abe1064"},
}}

const messageRepair = `INSERT INTO message_dedupe_scopes
SELECT m.context_id,m.session_id,COALESCE(i.instance_id,''),m.dedupe_key,m.id
FROM comitia_message_repairs r CROSS JOIN messages m ON m.id=r.message_id
LEFT JOIN message_instances i ON i.message_id=m.id
WHERE NOT EXISTS (SELECT 1 FROM message_dedupe_scopes d WHERE d.message_id=m.id)`

var messageRepairs = repair{queue: "comitia_message_repairs", sql: messageRepair}
