@echo off
rem freefall on PATH: the brain and the client in one command, and the other
rem subcommands (brain, client, mcp, doctor ...). See brain\launch.py.
rem The Start menu entry runs freefall.cmd one folder up instead.
"%~dp0..\brain\python\python.exe" -I -B "%~dp0..\brain\launch.py" %*
exit /b %ERRORLEVEL%
