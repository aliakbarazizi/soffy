/**
 * Lets the tab bar type into the terminal of a tab (to send a snippet). Each
 * terminal registers itself here for as long as it is mounted.
 */
export const terminalSenders = new Map<string, (command: string) => void>()
