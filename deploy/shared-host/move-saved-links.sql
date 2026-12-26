-- Run once, as the schema owner, when Silicon Accounts has moved to backend.accounts.teamofsilicons.com.
--
-- Commit keeps a copy of each account's photo link. Uploaded photos moved to Silicon Accounts' backend address; default
-- photos (iris.teamofsilicons.com) did not. Silicon Accounts also sends the new links itself (account.updated), so this
-- only makes sure that no old one is left. Running it again changes nothing.
BEGIN;
UPDATE commit.accounts
   SET pfp_url = 'https://backend.accounts.teamofsilicons.com/v1/photos/'
                 || substr(pfp_url, length('https://accounts.teamofsilicons.com/v1/photos/') + 1)
 WHERE starts_with(pfp_url, 'https://accounts.teamofsilicons.com/v1/photos/');
COMMIT;
