# Security

Report a security problem in private: open the **Security** tab of this repository, and click **Report a vulnerability**. Do not open a public issue.

A MergeFloor that you run yourself has no login. It listens on `127.0.0.1` only, unless you change `HOST`. The Docker image sets `HOST=0.0.0.0`, so publish its port on `127.0.0.1` only, as the README does. Do not open the port to a network.
The app uses your GitHub token to read data. It never writes to GitHub, and it never sends the token to the browser.

Only the newest version gets security fixes.
