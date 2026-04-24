# Relay v0.1.0 release notes (DRAFT)

**Status:** Code complete, automated tests green. Manual OS-specific verification DEFERRED — see below.

## Verified in CI/automated suite
- Rust workspace: 33 tests pass (--test-threads=1), zero clippy warnings on stable
- Frontend: TypeScript typechecks, 4 vitest cases pass, Vite builds
- Tauri backend: compiles on Linux; cross-platform drivers have mock-based unit coverage

## Deferred — require real hardware / passage of time
- macOS: unsigned .dmg install; right-click → Open; scheduled job fires at its time
- Windows: .msi install; SmartScreen clickthrough; Task Scheduler entry present; fires
- Linux: .AppImage + .deb install; crontab entry present; fires
- Reboot test per OS: create job, reboot, wait for next fire → confirm
- Kill -9 while scheduled fire due: run happens anyway, appears in history next open
- env -i minimal-env auth smoke on real claude binary
- Settings → Prepare for Uninstall: scheduler entries cleaned
- Playwright E2E: requires GUI session, not executed in bootstrap build

These checks must be performed on real hardware per OS before publishing v0.1.0.
