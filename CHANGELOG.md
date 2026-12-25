# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [2.1.1] - 2026-12-26

### Fixed

- Windows: one unreachable DNS server no longer stops the replies of the other servers from being
  read, so working servers are not reported as dead. Found and fixed by
  [Zortran](https://github.com/Zortran) ([#8](https://github.com/Mahiron-hq/ai-dns/pull/8)).

## [2.1.0] - 2026-12-21

### Added

- Linux: the window turns AI-DNS on and off and saves settings through `pkexec` (polkit asks for
  the administrator password); the packages install the polkit action.
- The confirmation before a change lists the switched-off DNS-over-HTTPS in browsers and the
  adapters where IPv6 is turned off.
- The signed provider list carries a serial number and an expiry date; AI-DNS refuses a list
  older than one it has already seen and a list that has expired.
- The provider list may also be signed with an offline backup key; the signing key file is
  protected by a password.
- Weekly CI run, Dependabot, an advisory check (`cargo audit`) and a check with the minimum Rust
  version; release builds start only after CI has passed for the same commit.
- Window animations: screens slide, the state sign and texts blend into the new state, the check
  mark draws itself, buttons light up and sink when pressed, messages, cards and sections slide
  open and closed, the main button and the progress blend into each other, the knob of a switch
  swells when pressed, stretches as it moves and squashes against the end, dialogs grow in and
  out over a fading blur, and the colours blend when the system switches between light and dark.
  With Windows animation effects turned off, everything changes at once.
- Setup asks whether to add `ai-dns` to `PATH` (on) and to start AI-DNS in the system tray when
  signing in to Windows (off); both can be chosen in a silent install with `/TASKS`.
- Notices pop up over the bottom of the window instead of pushing the content down: results of
  a run, "Saved", errors and the path of a written report. Their text can be selected and copied;
  they close by themselves unless the pointer rests on them, and errors stay until closed.
- Removing an own domain or address can be undone for a few seconds ("Undo").
- Text can be selected and copied where it is worth it: the state, messages, dialogs, the run
  log, paths and addresses.
- "Browse…" picks the folder of AI-DNS 1.x with the system dialog.
- The settings show third-party licenses; `THIRD-PARTY-NOTICES.txt` with the licenses of all
  built-in components ships with the program and the packages (`xtask notices <target>`).
- Escape goes back from the settings and answers a dialog with its safest choice; so does a
  click beside the dialog.
- Fields have examples and say what is wrong with a provider id or a log folder.
- Command line: short flags, `-v` for the version, a short help when no command is given, help
  and errors in the chosen language; `ai-dns --language ru` without a command saves the language;
  `ai-dns check` prints what it found.

### Changed

- egui 0.38, windows 0.101, ed25519-dalek 3 and other dependencies updated; the minimum Rust
  version is 1.95, the toolchain is pinned in `rust-toolchain.toml`.
- While AI-DNS is off, a service that answers through an unfamiliar address is shown as "the site
  answers" instead of "works through the proxy".
- Muted text and control outlines have more contrast.
- The hidden picture is 2048 px, decoded in the background, and encrypted with XChaCha20-Poly1305;
  its key is no longer in the repository.
- Windows folders come from the system instead of environment variables.
- Setup refuses to replace a newer installed version and asks before closing a running AI-DNS.
  The uninstaller lives in an `uninstall` folder with an "Uninstall AI-DNS" shortcut; it asks
  whether to keep settings and logs (yes by default) before it starts, then shows the network
  rollback in its own window without a console.
- Shorter texts without advice that states the obvious; the VPN warning only says where the
  traffic goes.
- The running clock of a step in the console ticks every 0.1 s.
- Windows: DNS servers, IPv6, NRPT rules and DNS-over-HTTPS are changed through CIM directly;
  PowerShell is no longer started, which saved about a second on every action.

### Fixed

- The details of a run keep their full height when AI-DNS is on, and they are shown again after
  the window is closed or hidden to the tray, until the next run.
- "Hide to tray" when the window is minimized works again (the window gets no frames while
  minimized since egui 0.38).
- Links open again, in the browser of the user rather than with administrator rights; copy and
  paste work in text fields.
- Settings are saved in the background, so the window no longer stops for a moment and
  animations no longer jump after a change.
- A closing section no longer ends with a jump.
- The "?" hint opens 0.45 s after the pointer comes onto it even if the pointer moves, and stays
  while the pointer is on the hint.

- Linux: a linked `/etc/resolv.conf` is restored as the link; before, rollback left no file and
  names stopped resolving.
- Linux: files keep their permissions under a strict umask (`resolv.conf` became readable by root
  only).
- `disable` works without trusted certificates in the system.
- Empty browser policy folders created by AI-DNS are removed on rollback.
- Linux: the timer runs AI-DNS only from a folder that only root can change, and the unit file
  quotes the path.
- Linux: when package removal cannot roll back, the rollback record and a copy of the program
  stay in `/var/lib/ai-dns` with instructions; the packages depend on the libraries the window
  needs.
- Windows: the lock that keeps one action at a time can no longer be taken by a program without
  administrator rights.
- DNS answers follow the CNAME chain of the question only; NXDOMAIN and REFUSED are told apart.
- Browsers are asked to restart when old IPv6 connections cannot be closed.
- Personal names are removed from reports in any letter case.

## [2.0.0] - 2026-12-15

AI-DNS is rewritten in Rust and now runs on Windows and Linux. The idea of a Linux version first
appeared in the [Zortran/ai-dns](https://github.com/Zortran/ai-dns) fork, thanks to its author; the
Linux version in 2.0 is written from scratch, building on the experience of that fork.

### Added

- A window with one main button, a three-step first-run guide, a status card, progress with a Stop
  button, and settings on one page. The command line `ai-dns-cli` keeps
  every action for scripts, with `status --json` and a `report` command.
- Linux: systemd-resolved (routing domains in a drop-in file) or a plain `/etc/resolv.conf`,
  browser policies for Chrome, Chromium, Edge and Brave, `.deb`, `.rpm` and `.tar.gz` packages.
- Windows installer and portable archive, for x64 and ARM64, Windows 10 1809 and later.
- Split mode, the default: only the checked services' domains go to the smart DNS (NRPT on
  Windows, routing domains on Linux); the rest keeps the current DNS. Full mode is optional.
- Detection of zapret, GoodbyeDPI, ByeDPI, SpoofDPI, Cloudflare WARP, VPN clients and local DNS
  proxies, with an automatic switch to split mode and a warning when a zapret host list contains a
  service domain.
- Detection of DNS interception on port 53; resolvers are then checked and used over
  DNS-over-HTTPS only.
- Microsoft Copilot and Grok (not checked by default), GitHub Copilot and Cursor (preferred).
- Windows: an icon next to the clock that shows the state and turns AI-DNS on or off, checks the
  sites, stops a running action, switches automatic checks off and quits. Quitting closes the
  window and turns AI-DNS off (a setting can keep it on). A "Start with Windows" switch, for the
  installed version only, brings the icon back at sign-in; without it AI-DNS is turned off at the
  first sign-in after a restart.
- Automatic checks that run only while AI-DNS is on: from the icon on Windows, from a systemd
  timer on Linux. They report a failure with a notification.
- The window follows the light or dark theme of the system and uses its interface font. A list
  shows every service with a coloured dot and the state in words; a thin line shows that a screen
  scrolls. Buttons and rows have focus outlines, the window can be used from the keyboard and is
  exposed to screen readers. Settings are on one page, with a choice of what minimizing does.
- The provider list in `catalog/` is signed with Ed25519, and the signature is checked before a
  downloaded list is used. A stale cache is used for at most 14 days.
- After a change the old connections to the AI services are closed and browsers are told to read
  their policies again, so a restart is usually not needed. If closing fails, the open browsers
  are named with a request to restart them. On Windows only IPv4 connections can be closed.
- `status` ends by saying whether AI-DNS is on, off, partly restored or changed by something
  else. `enable` on a system where it is already on and works changes nothing.
- The command line shows a running clock for the current step.
- Windows settings are changed through one PowerShell per run, so turning off takes a second or
  two instead of a quarter of a minute.
- The installer always shows the folder page, offers a Start menu shortcut (on by default, no
  folder), puts an "Uninstall AI-DNS" shortcut in the install folder and asks whether to delete
  settings and logs. Uninstalling stops if turning AI-DNS off fails.
- The Windows installer also installs `bin\ai-dns.exe` and adds that folder to the system `PATH`,
  so `ai-dns` works in any console; uninstalling removes the entry.
- While AI-DNS is on, the service status refreshes silently in the background every 15 minutes
  (in the tray or a minimized window), and once while it is off. The window and its service list
  pick up the fresh status; notifications and repair stay governed by automatic check settings.
- Notifications appear under the AI-DNS name and icon, and outdated ones are removed.
- The three Claude Code checks are shown as one row, and the service choices have clearer names.
- Release files are built in CI with a GitHub build attestation and `SHA256SUMS.txt`.

### Changed

- The version numbering was reset: the old PowerShell releases are 1.0.0 and 1.0.1, and this
  version is 2.0.0.
- The update check reads the list of releases and ignores the 3.1.2 notice meant for old PowerShell
  copies.
- A backup resolver is used only if it opens the same services as the main one. When a check
  fails after applying, AI-DNS retries without the backup, then with the next resolver, and rolls
  everything back if none works. Update rolls back the same way.
- The "VPN is running" warning is based on the real route and its metric, not on a process name,
  and a local system proxy is reported separately. Enabling stays possible.
- The window size and position are saved in `window.json`; a minimized window no longer leaves a
  tiny one at the next start.
- Every change is recorded before it is made and confirmed after, in `ledger.json`. Rollback
  reverts a setting only while it still holds the value AI-DNS set; an interrupted run is rolled
  back first by the next one. Changes made by 1.x and older builds are taken over
  by the first Enable or Disable.
- Settings moved to `%ProgramData%\AI-DNS\settings.json` (Windows) and `/etc/ai-dns/settings.json`
  (Linux) and can be changed by administrators only.
- Gemini is reported as "probably works": its web app checks the region again after sign-in,
  which cannot be checked from outside.
- DNS-over-HTTPS servers that speak only HTTP/2 are understood.
- Servers that do not answer are no longer asked about every site, which shortens the search.
- Five clicks on the version open a modal greeting with the cat picture on the left and a blurred
  window behind. The picture has a transparent background and is stored as an encrypted lossless
  WebP.
- New exit codes: 4 another run is in progress, 5 interrupted, 6 cancelled.

### Fixed

- Stopping Enable, Update or a check now ends in-flight network calls at once and shows that it is
  stopping; a stop rolls back what was already applied. The Stop button is disabled while turning
  off, which is not interrupted.
- While a VPN carries the traffic, the window shows a yellow warning and nothing re-picks or
  re-checks the servers. Toggling a VPN while AI-DNS is off starts no checks. After the VPN is
  turned off, the icon checks once and, if required services fail, picks and applies the servers
  again with a notification.
- Opening the window again reuses a status checked in the last two minutes instead of checking
  everything again.
- The "Save an archive for support" row has a question mark explaining what the archive contains.
- Minimizing to the icon is called "Hide to the tray" ("Скрыть в трей").

### Removed

- The PowerShell version. `src/providers.json` stays for six months so that 1.x copies keep
  receiving provider updates.
- The DoH template of Shecan, whose certificate has expired.
- The providers GeoHide EU, Astracat, XyZ DNS and Begzar, which no longer answer.

## [1.0.1] - 2026-11-26

### Fixed

- The first Enable failed to apply any browser policy with "Cannot bind argument to parameter
  'Records' because it is an empty collection" and finished with eight errors (#1).
- Disable removed browser policies, DoH templates and adapter DNS servers that only looked like
  the ones AI-DNS sets. It now reverts only what AI-DNS recorded as its own, leaves settings that
  were changed after Enable, and reports the rest. The same applies when Enable puts back an
  adapter after a failed search.
- A mixed static DNS list (an AI-DNS address next to another server) was saved as empty, so
  Disable could not restore the other server.
- A damaged backup.json was replaced by a new one, losing the original settings. Enable now stops
  before changing anything and keeps the damaged file aside if you choose to continue.
- A damaged settings.json was overwritten with defaults by the next update check. It is no longer
  written until a setting is changed in the menu, and a copy of the damaged file is kept then.
- An out-of-range waitSeconds in settings.json stopped every action with an unhandled error, and a
  fractional one was rounded.
- Enable removed AI-DNS NRPT rules even with NRPT switched off in the settings.
- -TestOnly asked for administrator rights and wrote logs, caches and the data directory. It now
  runs without elevation and writes nothing; -DryRun writes only its log. Status, run as
  administrator, no longer creates the data directory to cache the compiled engine.

### Changed

- The release archive is named `ai-dns-<version>-windows.zip`, and its checksum is in
  `SHA256SUMS.txt`.

## [1.0.0] - 2026-10-22

### Added

- `AI-DNS-Settings.bat`: a settings menu driven by the arrow keys. Every change is saved at once to
  `settings.json` next to the scripts, which Disable and Update never touch.
- Service modes: Required, Preferred and Not checked. ChatGPT and Claude are required by default,
  every other service is preferred.
- Own domains, validated when added and checked strictly: DNS answer, valid certificate, a complete
  page, and HTTP 403 or 451 counts as blocked unless it is a Cloudflare bot challenge.
- When a required service leaves no usable resolver, Enable names it and offers to remove it or make
  it preferred and continue without probing again. The menu marks it and removes it with one key.
- Default switches for every launcher, and settings for what Enable may change: IPv6, browser
  policies, `hosts`, NRPT routing and DoH templates.
- Own DNS servers, excluded providers and addresses, and a pinned provider.
- `-Action Status` and the matching menu item: the current configuration and a check of every
  service through the system resolver, without administrator rights.
- A notice about a new release, shown once per version before Enable, Disable or Update start, and
  `-NoUpdateCheck` to skip it.
- Release archives built by `tools/Build-Release.ps1`, and `tools/Record-Demo.ps1`, which renders the
  README demo GIF from the log of a real run.

### Changed

- Resolver selection weighs a required service above all preferred ones together, and the primary
  is chosen among resolvers that open every required service.
- Installation now starts from the release ZIP instead of a copy of the repository.
- `hosts` entries are commented out only for the services that are checked.

### Fixed

- `-ResetNetwork` could not start `netsh`: the path to `netsh.exe` contained a line break.
- A dry-run rollback reported the smart DNS as still configured and exited with code 3. It now
  reports how many adapters a real rollback would change.
- A dry-run rollback counted every browser policy twice.

## [0.9.0] - 2026-10-20

### Added

- `AI-DNS-Update.bat`: a full rollback, removal of every cached artefact, then a fresh selection with
  newly downloaded provider lists.
- Remote provider lists: this repository's `src/providers.json` and the DnsSwitch community list,
  each with a jsDelivr mirror, a 6-hour cache and a fallback to the stale copy.
- Discovery of current provider addresses through their DoH host names as well as their host names.
- 17 providers with 57 addresses in the bundled catalog (up from 8 providers with 19 addresses),
  described by a JSON schema that CI validates.
- `-DryRun` and `-Trace`, plus trace and dry-run copies of the three scripts in `tests/manual`.
- English console output, selected from the Windows UI language or with `-Language`.
- Brave browser policies.
- Pester tests, PSScriptAnalyzer and a compile check of the probe engine in GitHub Actions.

### Changed

- The logic lives in a PowerShell module (`src/`) driven by `AI-DNS.ps1`; the `.bat` files are thin
  launchers, so the three actions share one implementation.
- DNS polling sends every query from a single UDP socket, so a poll takes at most two 1.5 s rounds
  regardless of how many resolvers are dead. HTTPS checks run asynchronously.
- Options use PowerShell syntax: `-TestOnly`, `-NoWait`, `-Full`, `-ResetNetwork` and `-EnableIPv6`
  replace `/test`, `/nowait`, `/full`, `/deep` and `/ipv6`.
- Logs are kept in `%ProgramData%\AIDNS\logs`, and a rollback also writes one.

### Fixed

- Disable now turns IPv6 back on where Enable turned it off; previously it stayed off unless `/ipv6`
  was given.
- `%ProgramData%\AIDNS` is restricted to administrators. Before, a standard user could plant the
  compiled engine or a backup there and have the elevated script load or apply it.
- Backups are validated before use: only the browser policies this tool manages can be restored.
- The rollback recognised a hard-coded address list that had drifted from the one Enable used; both
  now derive it from the catalog and the recorded state.
- `hosts` entries are matched by host name instead of a substring, so `notchatgpt.com` is no longer
  disabled, and the file keeps its encoding and line endings.
- Native commands no longer turn their stderr output into script errors.

### Migration from earlier versions

Machines enabled by earlier versions can be rolled back by 0.9.0: the backup format is read as
before. IPv6 that earlier versions left disabled is reported, and `-EnableIPv6` turns it back on.

[2.1.1]: https://github.com/Mahiron-hq/ai-dns/releases/tag/v2.1.1
[2.1.0]: https://github.com/Mahiron-hq/ai-dns/releases/tag/v2.1.0
[2.0.0]: https://github.com/Mahiron-hq/ai-dns/releases/tag/v2.0.0
[1.0.1]: https://github.com/Mahiron-hq/ai-dns/releases/tag/v1.0.1
[1.0.0]: https://github.com/Mahiron-hq/ai-dns/releases/tag/v1.0.0
[0.9.0]: https://github.com/Mahiron-hq/ai-dns/tree/c771289
