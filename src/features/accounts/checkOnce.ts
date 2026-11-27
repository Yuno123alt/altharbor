// Cookies are checked once per app session, when the Accounts list first shows (after unlock in master
// mode). A restored backup's accounts come back unchecked, so an import asks for that check again.
let checked = false;

/** True the first time in a session (or after `checkAgainOnNextShow`); false after that. */
export const firstCheckDue = () => !checked;
export const markChecked = () => {
  checked = true;
};
export const checkAgainOnNextShow = () => {
  checked = false;
};
