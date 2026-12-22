---
name: send-secret
description: Send a secret (password, API key, token, connection string, certificate, private key) from this machine to another of Josh's machines (the desktop, studio-box-1, studio-box-2, merger-box), or ask another machine for one this session is missing, without the secret ever appearing in the conversation. Use when he says "/send-secret", "give studio-box-2 the database password", "share this key with the other box", "get the API key from the desktop", "copy this .env to merger-box", or when work here is stopped by a secret that another machine has.
allowed-tools: Bash({exe} secret:*), Bash({exe} send --check:*)
---

<!-- Written by Workflow (`wf-daemon skill`) each time it is updated. Change it there: crates/wf-daemon/src/carry/secret.md -->

# Send a secret to another machine, or ask for one

**Never let a secret into the conversation.** Do not open, print, `cat`, `grep`, `echo` or paste a
file or variable that holds one, on either machine, before or after sending. You need only its name.
To see which entries a file has, without what they hold:

```
"{exe}" secret names "<file>"
```

If Josh pastes a secret into the chat, do not repeat it. Say that it is now in the history, so
it is best replaced, and ask for it to be put in a file instead.

## Send one this machine has

Only when Josh asked for it to be sent.

```
"{exe}" secret send <machine> --in "<file>" --name <ENTRY>
```

## Ask for one this machine is missing

You may do this without being asked to. Josh gets a window on the desktop's screen and nothing
leaves the other machine without a yes there. Say in the conversation what you are asking for and
why, then run it with the longest timeout (600000):

```
"{exe}" secret get <machine> --to "<file here>" --name <ENTRY>
```

## The rest of the command, the same for both

- **Machines:** `desktop`, or a box by its name, such as `studio-box-2`. If you do not know which
  machine has it, ask.
- **One entry or a whole file:** `--name` is one entry of a `.env` or `.json` file (`outer/inner`
  for one inside another, with no slash in front). Without it the whole file goes, for a certificate
  or a key file. No other kind of file can take a single entry.
- **Where on the other machine:** the same file in its copy of the same project. For another place
  use `--to` when sending, `--in` when getting: a path in the project, or a full one. Keep the
  quotes: `~` has to mean that machine's home folder.
- **Another name where it lands:** `--as <ENTRY>`.

Sending to or from some machines, merger-box among them, also puts a window on the desktop's screen,
so use the longest timeout for those too.

## What the exit code means

| code | do this |
|---|---|
| 0 | It is there, and was read back to check. Tell Josh the machine, the file and the entry's name. |
| 7 | Josh said no. Do not ask again, and do not look for the secret another way. |
| 6 | Something different is already there, and nothing was changed. Say which, and **ask** before running it again with `--replace`. Never add `--replace` on your own. |
| 5 | It is waiting: for the desktop to be on, or for a yes on its screen. Tell Josh. The `--check` command it printed says later what came of it. |
| 1 or 2 | It did not go. Tell Josh the reason it printed. If it says git would share the file, offer to add it to `.gitignore` there. |

Do not fall back to `scp`, `send-file` or pasting when it fails.

## Using it afterwards

Let the program read the file itself, or load it without printing it
(`set -a; . ./.env; set +a; <command>`). Do not put it on a command line, in a commit, or in a log.
