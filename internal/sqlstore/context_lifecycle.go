package sqlstore

import (
	"database/sql"
	"time"

	"github.com/krimvp/comitia/internal/model"
)

const contextLifecycleSchema = `
CREATE TABLE IF NOT EXISTS context_archives (context_id TEXT PRIMARY KEY REFERENCES contexts(id), archived_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS context_creators (context_id TEXT PRIMARY KEY REFERENCES contexts(id), creator_grant_id TEXT NOT NULL REFERENCES grants(id), creating_grant_id TEXT NOT NULL REFERENCES grants(id));
CREATE INDEX IF NOT EXISTS context_creators_grant ON context_creators(creating_grant_id);
`

func (x *sqlStore) PutContextCreator(contextID, creatorGrantID, creatingGrantID string) error {
	_, err := x.q.Exec("INSERT INTO context_creators VALUES(?,?,?)", contextID, creatorGrantID, creatingGrantID)
	return err
}

func (x *sqlStore) ChildContextCount(grantID string) (int, error) {
	var count int
	err := x.q.QueryRow("SELECT COUNT(*) FROM context_creators WHERE creating_grant_id=?", grantID).Scan(&count)
	return count, err
}

func (x *sqlStore) PutContextArchive(contextID string, at time.Time) error {
	_, err := x.q.Exec("INSERT OR IGNORE INTO context_archives VALUES(?,?)", contextID, model.TS(at))
	return err
}

func (x *sqlStore) ContextArchivedAt(contextID string, now time.Time) (*time.Time, error) {
	var explicit, creator sql.NullString
	err := x.q.QueryRow(`SELECT a.archived_at,cr.creator_grant_id FROM contexts c
LEFT JOIN context_archives a ON a.context_id=c.id LEFT JOIN context_creators cr ON cr.context_id=c.id
WHERE c.id=?`, contextID).Scan(&explicit, &creator)
	if err != nil {
		return nil, dbErr(err)
	}
	return x.contextArchiveTime(explicit, creator, now)
}

func (x *sqlStore) contextArchiveTime(explicit, creator sql.NullString, now time.Time) (*time.Time, error) {
	at := nullTime(explicit)
	if creator.Valid {
		end, err := x.creatorGrantEnd(creator.String)
		if err != nil {
			return nil, err
		}
		if !end.After(now) && (at == nil || end.Before(*at)) {
			at = &end
		}
	}
	return at, nil
}

func (x *sqlStore) creatorGrantEnd(grantID string) (time.Time, error) {
	return x.grantPolicy().End(grantID)
}

// Children written by older binaries have no context_creators row. The
// triggers queue each child, and each grant that may be its creator grant,
// until the row exists; creatorRepair fills it on the next open.
const creatorRepairQueue = `CREATE TABLE IF NOT EXISTS comitia_creator_repairs (context_id TEXT PRIMARY KEY REFERENCES contexts(id) ON DELETE CASCADE);
`

const creatorRepairTriggers = `CREATE TRIGGER IF NOT EXISTS comitia_creator_repair_enqueue AFTER INSERT ON context_parents BEGIN
 INSERT OR IGNORE INTO comitia_creator_repairs VALUES(NEW.context_id);
END;
CREATE TRIGGER IF NOT EXISTS comitia_creator_grant_repair_enqueue AFTER INSERT ON grants BEGIN
 INSERT OR IGNORE INTO comitia_creator_repairs SELECT context_id FROM context_parents WHERE context_id=NEW.context_id AND NOT EXISTS (SELECT 1 FROM context_creators WHERE context_id=NEW.context_id);
END;
CREATE TRIGGER IF NOT EXISTS comitia_creator_repair_complete AFTER INSERT ON context_creators BEGIN
 DELETE FROM comitia_creator_repairs WHERE context_id=NEW.context_id;
END;
`

var creatorBackfill = backfill{
	// Queue children that no trigger saw; creatorRepair drains them.
	// contextLifecycleSchema once filled context_creators directly, which is
	// an equivalent completed run.
	sql:     `INSERT OR IGNORE INTO comitia_creator_repairs SELECT p.context_id FROM context_parents p WHERE NOT EXISTS (SELECT 1 FROM context_creators c WHERE c.context_id=p.context_id);`,
	objects: []string{"context_creators", "comitia_creator_repairs", "comitia_creator_repair_enqueue", "comitia_creator_grant_repair_enqueue"},
	legacy:  []string{"4f9ba9faf491ff72bd4193a88a787173f95c5652279f5c7309072d542abe1064", "603eddc13f3d002600d599ffa87e5158a1bccd518e9039daf2580c655dfb09a9"},
}

var creatorRepair = `INSERT OR IGNORE INTO context_creators
SELECT p.context_id,g.id,g.parent_grant_id
FROM comitia_creator_repairs r CROSS JOIN context_parents p ON p.context_id=r.context_id
JOIN grants g ON g.id=(
 SELECT g2.id FROM grants g2 JOIN grants source ON source.id=g2.parent_grant_id
 WHERE g2.context_id=p.context_id AND g2.session_id=p.creator_session_id AND g2.issuer_session_id=p.creator_session_id
 AND source.context_id=p.parent_context_id ORDER BY ` + sortableTime("g2.created_at") + `,g2.id LIMIT 1
)`

var creatorRepairs = repair{queue: "comitia_creator_repairs", sql: creatorRepair}
