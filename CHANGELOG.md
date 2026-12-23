# Changelog

All notable changes to MagicMic are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

During releases, `scripts/release-notes.ps1` uses this file for the GitHub Release body:
- If `## [Unreleased]` has entries, those curated notes are published and promoted to `## [vX.Y.Z] - YYYY-MM-DD` on `main`.
- If `## [Unreleased]` is empty, release notes are automatically grouped from commit messages since the previous tag.

## [Unreleased]

## [v0.5.0] - 2026-12-23

### Added
- **Auto-updater**: Check for new GitHub releases, verify downloads with SHA-256 against `SHA256SUMS.txt`, swap executables safely before relaunch, and open release notes from the app.
- **USB mic reset**: Added an elevated "Reset Mic USB Device (Admin)..." action in the tray and Settings to restart wedged USB audio interfaces via `pnputil.exe`.
- **Desktop notifications**: Show native Windows tray notifications when the microphone disconnects or reconnects (configurable in Settings via "Desktop notifications on mic disconnect").
- **Dev logging**: Dev builds (`-dev`) now write logs to `%APPDATA%\MagicMic\magicmic-dev.log` by default, with single-file rotation (`magicmic-dev.prev.log`).

### Fixed
- **Audio recovery**: Added manual "Reconnect Audio" handling, reset stale input activity state, and fixed underrun recovery re-priming and drift rate-window measurement.
- **UI stability**: Moved `ShellExecuteW` / `ShellExecuteExW` calls (USB reset and Release Notes links) off the GPUI UI thread to prevent re-entrancy crashes.

## [v0.4.0] - 2026-12-21

### Added
- Auto-detect and reconnect disconnected microphones without requiring manual reselection.

### Fixed
- Prevent steady-state audio drops with drift compensation, event-driven wakeup, and Pro Audio thread priority.

## [v0.3.0] - 2026-12-19

### Added
- Descriptive tooltips across dashboard and setup wizard controls.

### Fixed
- Occluded modal and popover backdrops and fixed the setup wizard audition toast.
- Resolved workspace clippy warnings and made headless `magicmic-audio` tests resilient to CI timing.

### Changed
- Automated post-release workspace version bumps in the release workflow.

## [v0.2.0] - 2026-12-18

### Added
- First-launch Guided Setup modal prompt.
- Auto-update the Windows startup path when the MagicMic executable moves.

## [v0.1.0] - 2026-12-18

### Added
- Initial MagicMic release with DSP voice chain, calibration wizard, WASAPI audio engine, and GPUI desktop app.
- Audition playback with time-aligned taps, typing test, VoIP target profiles, and save/revert flow.
- Embedded release version metadata, application icon, Windows release workflow, and MIT license.

### Fixed
- Removed AI wet/dry echo, paced audition playback strictly at 1x realtime, stopped idle monitor false dropouts, and renamed xruns to drops.
- Simplified the profile path to `%APPDATA%\MagicMic` and upgraded `actions/checkout` to v6.
