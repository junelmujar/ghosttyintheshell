I'll read the attached file and convert it to Markdown.

Read 
Completed with input: {
  "path": "/Users/junelmujar/Library/Application Support/Code/agentSessionData/02a748d7-3c20-414c-8e7c-947890a7cfc6/attachments/0fa2de12-b818-43c2-81de-10bf530791b0/Untitled-40.txt"
}

# Layout

**Sidebar (left):** entries are grouped into "Commands" and "SSH connections". Each one shows an icon, its name, the command or `user@host`, and a green dot while it's running. There's a filter box at the top, and the footer has "New entry" plus an "N running · Stop all" line.

**Content pane (right):** this hosts the terminals. A command entry gets one terminal. An SSH entry gets one terminal per host, laid out as splits (2×2 for 4 hosts) or as tabs. You can switch between the two from the header.

## What you can do

- **Start and stop:** hover an entry for a play/stop button, double-click it, use the Start/Stop/Restart buttons in the header, or press `⌘↵`. A stopped entry shows a summary of what it will run and a "Start session" button. You can close a single host's terminal, and the session stops when the last one closes.
- **Add and edit:** the form has a Command / SSH switch.
  - **Command:** command, working directory, environment variables, and restart-on-exit.
  - **SSH:** a list of hosts where each row is user, host and port. Pasting `user@host:port` fills all three. It also has identity file, extra options, splits or tabs, and "send keystrokes to every host". A "Runs" preview shows the exact command line.
- **Remove:** "Delete" in the edit form asks you to confirm in place. Right-clicking an entry gives Start/Stop, Restart, Edit, Duplicate and Delete.
- **Broadcast:** for multi-host SSH entries, anything you type goes to every host at once, with a banner while it's on.