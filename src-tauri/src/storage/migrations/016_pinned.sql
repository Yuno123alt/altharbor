-- Pinned accounts: listed after MAIN and before the rest of their group.
ALTER TABLE accounts ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
