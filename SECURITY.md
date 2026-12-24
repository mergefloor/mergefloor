# Security

Report a security problem in private: open the **Security** tab of this repository, and click **Report a vulnerability**. Do not open a public issue.

MergeFloor has no login. It listens on `127.0.0.1` only, unless you change `HOST`. Do not open its port to a network.
The app uses your GitHub token to read data. It never writes to GitHub, and it never sends the token to the browser.

Only the newest version gets security fixes.
