@echo off
rem freefall: start the brain on 127.0.0.1:8765 unless one runs, ask for the
rem task, run the client, stop the brain. Client flags: freefall --help.
"%~dp0..\brain\python\python.exe" -I -B "%~dp0..\brain\launch.py" %*
exit /b %ERRORLEVEL%
