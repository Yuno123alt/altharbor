-- AltHarbor: an account's Roblox password, encrypted by the vault like its cookie (AAD names the
-- user id). Set only by the signup assistant's confirmed commit or an encrypted backup restore.
ALTER TABLE accounts ADD COLUMN password BLOB;
