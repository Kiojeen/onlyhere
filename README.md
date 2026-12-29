# onlyhere

**If this disk died today, what would be gone for good?**

Backup programs tell you what they copied. Git tools tell you what one project has not pushed. `onlyhere` looks at the whole home folder and lists what exists only on this computer:

- **Keys and secrets**: SSH and GPG keys, Android signing keys, password databases, `.env` files. Only their paths are shown, never what is inside.
- **Git work no server has**: projects with no remote, commits not pushed on any branch, stashes, uncommitted files. A remote that is only a folder on the same computer does not count.
- **Everything outside git**, checked against your backup and grouped by folder.

It only reads. It never changes a file and never uses the network.

## Install

```
cargo install --path .
```

Needs Linux, Rust and `git`.

## Use

```
onlyhere                                  # your home folder
onlyhere --backup /run/media/me/disk      # leave out what is on the backup disk
onlyhere --safe ~/Nextcloud               # a folder that is synced elsewhere
onlyhere --all                            # every file, and everything it skipped
onlyhere ~/Projects --json
```

A backup may hold the folder itself (`disk/Documents`), your user folder (`disk/me/Documents`) or the full path (`disk/home/me/Documents`). A file counts as backed up when size and time match. `--verify` compares the content too, and is slow.

A backup on the same physical disk is refused, because it would be lost together with the original.

## Limits

- "Pushed" means as of your last push or fetch. If the project was deleted on the server since, it cannot know.
- It does not know which folders are synced to a cloud. Name them with `--safe`.
- It reads plain copies. It cannot look inside restic, borg, tar or Timeshift archives.
- Caches, `node_modules`, build folders and the trash are skipped. `--all` lists every one, so you can check.
- Files ignored by git are counted, but only keys and secrets among them are listed as at risk. Look at the rest with `--all`.
- Commits that no branch, tag or stash leads to are not reported, and neither are Git LFS files that were not uploaded.
- Other disks and links that leave the folder are not entered. `--all` lists them.
