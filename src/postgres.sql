CREATE TABLE IF NOT EXISTS shared_notes(
    session_id TEXT NOT NULL,id TEXT NOT NULL,description TEXT NOT NULL,created_at TEXT NOT NULL,
    line_count BIGINT NOT NULL,body TEXT NOT NULL,PRIMARY KEY(session_id,id));
CREATE TABLE IF NOT EXISTS shared_attachments(
    owner TEXT NOT NULL,id TEXT NOT NULL,body BYTEA NOT NULL,PRIMARY KEY(owner,id));
CREATE TABLE IF NOT EXISTS deployment_init(step TEXT PRIMARY KEY,done BIGINT NOT NULL);

CREATE OR REPLACE FUNCTION unixepoch() RETURNS BIGINT LANGUAGE SQL VOLATILE
AS $$ SELECT floor(extract(epoch FROM clock_timestamp()))::bigint $$;

CREATE OR REPLACE FUNCTION json_extract(document TEXT, path TEXT) RETURNS TEXT
LANGUAGE SQL IMMUTABLE STRICT AS $$
SELECT document::jsonb #>> string_to_array(substr(path,3),'.')
$$;

CREATE OR REPLACE FUNCTION json_type(document TEXT, path TEXT) RETURNS TEXT
LANGUAGE SQL IMMUTABLE STRICT AS $$
SELECT CASE t WHEN 'string' THEN 'text' ELSE t END
FROM (SELECT jsonb_typeof(document::jsonb #> string_to_array(substr(path,3),'.')) AS t) s
$$;
