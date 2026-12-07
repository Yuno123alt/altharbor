-- AltHarbor: the ban Roblox last reported for an account (NULL reason: none; NULL end: permanent),
-- and when its cookie was last replaced (NULL: still the one it was added with).
ALTER TABLE accounts ADD COLUMN ban_reason TEXT;
ALTER TABLE accounts ADD COLUMN ban_end INTEGER;
ALTER TABLE accounts ADD COLUMN cookie_at INTEGER;
