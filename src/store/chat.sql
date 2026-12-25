-- Chat is authoritative for messages and membership. Only local routing state lives here.
CREATE TABLE IF NOT EXISTS chat_bindings(
    site TEXT NOT NULL, owner TEXT NOT NULL, principal TEXT NOT NULL, subject TEXT NOT NULL UNIQUE,
    policy TEXT NOT NULL, bound INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(site,owner,principal));
CREATE TABLE IF NOT EXISTS chat_routes(
    subject TEXT NOT NULL, scope TEXT NOT NULL, state TEXT NOT NULL,
    PRIMARY KEY(subject,scope));
CREATE TABLE IF NOT EXISTS chat_reader(
    site TEXT PRIMARY KEY, worker TEXT NOT NULL, expires BIGINT NOT NULL);
