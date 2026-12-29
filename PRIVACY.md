# Privacy policy

Lucis Rover is a desktop file manager. It does not include telemetry, analytics, advertising,
crash reporting or user accounts. The project maintainer does not receive data from the app.

## Data stored on your PC

Settings, session state, bookmarks, tags, workspaces, saved searches, operation history and
search indexes are stored locally in your Windows user profile, or beside the app in portable
mode. Lucis Rover does not upload them.

If Lucis Rover stops because of an internal error, it saves a crash report (version, Windows
build, the error and where it happened) in `%LOCALAPPDATA%\LucisRover\crash-reports` and offers
to show it. The report is never sent; you can attach it to an issue yourself. The newest ten are
kept.

Cloud connection settings stay on your PC. Their encryption key is stored in Windows Credential
Manager. Diagnostics in **Settings → About** are copied to the clipboard only when you choose
to copy them after previewing them.

## When Lucis Rover connects to the network

| Purpose | When it happens | Who receives the request |
|---|---|---|
| Lucis Rover update check | At startup by default. Choose **Manual** under **Settings → Updates** to check only when you ask. | GitHub, or the update URL/folder you configure |
| Update download | When you install an update, or automatically if you choose **Install automatically** | GitHub, or your configured update source |
| Optional components (Everything, Git, rclone, WinFsp, WSL) | Only when you select them in setup or choose install/update/check actions in **Settings → Components** | Windows Package Manager (WinGet) sources and GitHub; rclone's own update check/self-update for a bundled rclone; Microsoft, through `wsl.exe`, for the WSL install/update action |
| Remote images in Markdown previews | Only when you choose **Load image** or **Load all images** in Quick Look for a Markdown file whose images have web addresses; the download uses Windows' `curl.exe` | The web server named in each image address |
| Locations and services you use | When you open network shares or mapped drives, WebDAV folders (`https://` addresses opened from the network dialog) or FTP sites (`ftp://` addresses, which open in Windows Explorer), or connect cloud storage | The servers or cloud providers you choose |

These requests include standard connection information, such as your IP address, received by
the services above under their own privacy policies; see GitHub's
[privacy statement](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement).
Silent installation does not download optional software.

Separately installed applications, such as Everything, Git, rclone and WinFsp, follow their
own publishers' privacy policies.

## Contact

Ask privacy questions through the project's
[GitHub Issues](https://github.com/Saiful-Islam-Sakib/LucisRover/issues).
