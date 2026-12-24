CREATE TABLE accounts (
  name TEXT PRIMARY KEY,
  auth TEXT NOT NULL,          -- SHA-256 of what the password proves
  recovery TEXT NOT NULL,      -- SHA-256 of what the recovery key proves
  box TEXT NOT NULL,           -- locked with the password
  rbox TEXT NOT NULL,          -- the same, locked with the recovery key
  made INTEGER NOT NULL,
  changed INTEGER NOT NULL
) WITHOUT ROWID;

-- Wrong passwords and new accounts, counted per sender. Rows are short-lived.
CREATE TABLE tries (
  who TEXT PRIMARY KEY,
  n INTEGER NOT NULL,
  until INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX tries_until ON tries(until);
