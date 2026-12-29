<p align="center"><img src="assets/icon.png" width="128" alt="onlyhere logo: three eggs in one basket"></p>

# onlyhere

**If this disk died today, what would be gone for good?**

Backup programs tell you what they copied. Git tools tell you what one project has not pushed. `onlyhere` looks at the whole home folder and lists what exists only on this computer:

- **Keys and secrets**: SSH and GPG keys, Android signing keys, password databases, `.env` files. Only their paths are shown, never what is inside.
- **Git work no server has**: projects with no remote, commits not pushed on any branch, stashes, uncommitted files. A remote that is only a folder on the same computer does not count.
- **Everything outside git**, checked against your backup and grouped by folder.

It only reads. It never changes a file and never uses the network.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/pictures/results-dark.png">
  <img src="docs/pictures/results-light.png" alt="The answer after a scan: 4 keys and secrets, work in 3 of 5 repositories, and 81.4 MB of other files are only here. Below, the Documents folder is open and a PDF with an Arabic name is chosen.">
</picture>

## Install

Download it from [Releases](https://github.com/Kiojeen/onlyhere/releases) and unpack it. The programs are not signed: on Windows choose **More info**, **Run anyway**. On macOS run `xattr -dr com.apple.quarantine onlyhere` in the folder where you unpacked it.

Or build it with [Rust](https://rustup.rs):

```
cargo install --path .
```

Needs Rust and `git`. This builds the command `onlyhere` and the window `onlyhere-ui`. For the command alone, with far fewer packages: `cargo install --path . --no-default-features`.

It is made for Windows, Linux and macOS. The automatic tests pass on all three. The window was only tried on Windows 10 so far.

## The window

Start `onlyhere-ui`, or `onlyhere-ui <folder>`.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/pictures/setup-dark.png">
  <img src="docs/pictures/setup-light.png" alt="The start: one sentence that says which folder is looked at, which backup it is compared with and what is left out. Each part can be clicked. Below it are a box for comparing content and the Scan button.">
</picture>

- The sentence is the whole setup. Click the folder, the backup or the synced folders to change them.
- After a scan, the three numbers switch between keys and secrets, git work, and everything else. Folders and projects open in place.
- Type to filter by name or path. "Show in folder" opens the file manager at the chosen row.
- The link at the bottom right lists what was not searched, and why.
- A scan can be cancelled at any time.

The keys work too: Tab moves between the parts, the arrows walk through the list and open or close a folder, and Enter opens it.

## The command

```
onlyhere                                  # your home folder
onlyhere --backup /run/media/me/disk      # leave out what is on the backup disk
onlyhere --backup E:\                     # the same on Windows
onlyhere --safe ~/Nextcloud               # a folder that is synced elsewhere
onlyhere --all                            # every file, and everything it skipped
onlyhere ~/Projects --json
```

## What counts as backed up

A backup may hold the folder itself (`disk/Documents`), your user folder (`disk/me/Documents`) or the full path (`disk/home/me/Documents`, and on Windows `disk\Users\me\Documents` or `disk\C\Users\me\Documents`).

A file counts as backed up when size and time match. Times may differ by two seconds, because USB drives (FAT and exFAT) are not more exact than that. On such drives all times can also seem to move by whole hours, with summer time or in another time zone. Then the content of the two files is compared, and only equal files count. The first check after such a change is slower for that reason. `--verify` always compares the content, and is slow.

A backup on the same physical disk is refused, because it would be lost together with the original. On Windows `C:` and `D:` are often one disk, so the disk is checked and not the letter. For a network drive on Windows or macOS, a virtual disk or a storage pool this cannot be found out. Then the backup is used, with a warning that you should make sure yourself.

## Limits

- "Pushed" means as of your last push or fetch. If the project was deleted on the server since, it cannot know.
- It does not know which folders are synced to a cloud. Name them with `--safe`. A folder that looks like one, such as OneDrive, is only suggested.
- Files that are only in the cloud (OneDrive, iCloud) are never opened, as that would download them. They are not counted as only here, and `--all` lists them. A repository with such files is shown as not checked.
- It reads plain copies. It cannot look inside restic, borg, tar, Timeshift, File History or Windows image backups.
- Caches, `node_modules`, build folders and the trash are skipped. `--all` lists every one, so you can check. `AppData` and `Library` are searched, apart from the caches in them.
- Files ignored by git are counted, but only keys and secrets among them are listed as at risk. Look at the rest with `--all`.
- Commits that no branch, tag or stash leads to are not reported, and neither are Git LFS files that were not uploaded.
- Git refuses a repository that belongs to another user. It is then shown as not checked, and never as pushed.
- In a backup, a repository that borrows commits from another one (`git clone --shared`) or a copied worktree protects nothing.
- Other disks and links that leave the folder are not entered. `--all` lists them.

## Licence

[MIT](LICENSE). The window uses [Slint](https://slint.dev), which has its own licence.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)
