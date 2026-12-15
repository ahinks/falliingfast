@echo off
rem The Freefall brain's command line: freefall-brain serve | doctor | run | models | mcp ...
rem Runs on Freefall's own Python, isolated from the user's PYTHON* settings.
"%~dp0..\brain\python\python.exe" -I -B -m freefall.cli %*
exit /b %ERRORLEVEL%
