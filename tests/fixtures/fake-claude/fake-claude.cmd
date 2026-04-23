@echo off
if defined FAKE_CLAUDE_STDOUT echo %FAKE_CLAUDE_STDOUT%
if defined FAKE_CLAUDE_STDERR echo %FAKE_CLAUDE_STDERR% 1>&2
if not defined FAKE_CLAUDE_SLEEP set FAKE_CLAUDE_SLEEP=0
if not defined FAKE_CLAUDE_EXIT set FAKE_CLAUDE_EXIT=0
powershell -NoProfile -Command "Start-Sleep -Seconds %FAKE_CLAUDE_SLEEP%"
exit /b %FAKE_CLAUDE_EXIT%
