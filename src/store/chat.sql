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

-- The subject is a unique local binding, including site, owner and Agent.
-- A scope may have many matters but just one unclaimed reception per audience.
CREATE TABLE IF NOT EXISTS chat_matters(
    subject TEXT NOT NULL, scope TEXT NOT NULL, audience TEXT NOT NULL, mid TEXT NOT NULL,
    reception INTEGER NOT NULL, private_return INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(subject,mid));
CREATE UNIQUE INDEX IF NOT EXISTS chat_reception ON chat_matters(subject,scope,audience) WHERE reception=1;
CREATE TABLE IF NOT EXISTS chat_receipts(
    subject TEXT NOT NULL, scope TEXT NOT NULL, message TEXT NOT NULL, audience TEXT NOT NULL,
    peer TEXT NOT NULL, anchor TEXT NOT NULL, mid TEXT NOT NULL, reason TEXT NOT NULL,
    reply_mid TEXT NOT NULL, sending INTEGER NOT NULL DEFAULT 0,
    eid TEXT NOT NULL UNIQUE, revision TEXT NOT NULL, PRIMARY KEY(subject,scope,message));
CREATE INDEX IF NOT EXISTS chat_receipt_target ON chat_receipts(subject,scope,mid);
CREATE TABLE IF NOT EXISTS chat_links(
    subject TEXT NOT NULL,scope TEXT NOT NULL,audience TEXT NOT NULL,peer TEXT NOT NULL,
    anchor TEXT NOT NULL,mid TEXT NOT NULL,answers TEXT NOT NULL,expires BIGINT NOT NULL,
    PRIMARY KEY(subject,scope,audience,peer,anchor));
CREATE INDEX IF NOT EXISTS chat_open ON chat_links(subject,scope,audience,peer,expires);
CREATE INDEX IF NOT EXISTS chat_link_target ON chat_links(subject,mid,expires);
CREATE TABLE IF NOT EXISTS chat_outgoing(
    subject TEXT NOT NULL,scope TEXT NOT NULL,op TEXT NOT NULL,doc TEXT NOT NULL,
    PRIMARY KEY(subject,op));
CREATE INDEX IF NOT EXISTS chat_outgoing_scope ON chat_outgoing(subject,scope);
CREATE TABLE IF NOT EXISTS chat_rule_failures(
    subject TEXT PRIMARY KEY,revision TEXT NOT NULL,errors INTEGER NOT NULL);
