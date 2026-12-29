# MergeFloor

See the pace of your software factory, and what blocks it. MergeFloor is a dashboard that shows how fast your GitHub repos move, and where the work gets stuck. You run it yourself, and your data stays on your machine.

Website: [mergefloor.com](https://mergefloor.com)

- **Speed:** merged PRs per hour, opened PRs, and median time to merge. Each value has a comparison with the period before.
- **Stuck work:** open PRs with no activity for 1 to 30 days, oldest first, with links.
- **Production line:** where each open PR waits: CI, review, merge, or rework. The longest queue has the bottleneck mark.
- **Machine state per repo:** Speeding up, Running, Slowing, Stopped or Idle.

Select repos with **Choose repos**. Type `owner/repo` to add a repo that is not in your list.

Patterns work in two places:

- **Choose repos:** type `my-org/*` or `me/tool-*` to track all matching repos. New matching repos appear within 30 minutes. Archived repos are not included.
- **Repos filter:** type one or more patterns, separated by commas. All numbers, the chart and the lists then use only these repos. Each tracked pattern also has a button.

In the filter, `owner/repo` is an exact name, and a word without `/` matches a part of the name.

## Focus

The page groups repos in areas, and shows which share of the work each area gets.

**With GitHub topics (best):** give a repo a topic that starts with `focus-`. The app makes the area from the topic, so there is nothing to set up in the app.

```sh
gh repo edit owner/repo --add-topic focus-social     # area "Social"
```

The app reads topics every 30 minutes, or at once after **Sync now**. It reads them only for repos in your own list.

**With rules:** click **Edit areas** for repos without such a topic. A rule is `owner/repo`, `owner/name-*` or `topic:name`.

The first match wins: a `focus-` topic, the exact repo name, `topic:name`, then the most exact pattern.
The share of an area is its part of all PRs that opened, merged or closed in the period. Each PR counts once.
Click an area to filter the page, or type `area:Coding` in the filter.

## Stale graph

GitHub gives only the last update of a PR. So the app reads the timeline of each PR that lived for a day or longer once, and records activity after that.
Until this first read is complete, the graph can show too many stale PRs in the past.

## Issue to merged PR

This block shows the median, p95 and p99 of the time from the start of an issue to the merge of the PR that closes it.
Each issue counts once, at the first merge that closes it. The block also lists the slowest issues.

Only issues that GitHub links to the PR count, for example with `Closes #12` in the PR text. A plain mention such as `#12` does not count.
The block shows how many merged PRs have a linked issue. When this number is low, the times show only a small part of the work.

## Production line

An open PR waits at one station. The first match in this list wins:

1. **In work:** the PR is a draft.
2. **Rework:** the PR has a conflict, a failed check, or requested changes.
3. **CI:** checks run now.
4. **Review:** a review is required.
5. **Ready to merge:** nothing above blocks the merge.

The bottleneck is the station with the most waiting PRs. Drafts do not count. An inspection of all open PRs runs every 3 minutes at most.
The wait starts when the app sees the PR move. For the first look, it starts at the last activity.

## Max values

Select **Set max values** to give a max to a value. When a value is over its max, a red siren turns on its tile or station, and a red bar at the top lists it.
The siren has no sound. It turns off when the value is at its max or below. An empty field has no max.

You can set a max for the open, stale and opened PRs, the median time to merge, the times from issue to merged PR, and the count and median wait of each station.
The siren compares the values that the page shows, so the period and the filters change the result.

## Time span

Choose a preset, **Last…** for any number of minutes, hours, days or weeks, or **From – to…** for exact times. An empty **To** means now.
The start can be one year ago at most. The app keeps two years, because it compares each period with the same length of time before it.

## Give a value to an agent

Each label has a copy button. It copies the name of the value, the value now, its meaning, a link to it on the page, and a command that reads only this value again.
Paste the text to your agent and add the goal, for example "Take this to half the time". The agent can then measure before and after its work.

```sh
curl -s 'http://localhost:4870/api/dashboard?window=7d&filter=my-org/*&path=lead.current.p95'
# {"path":"lead.current.p95","value":639000000}
```

A path uses dots, and brackets for an item in a list: `repos[my-org/web].current.merged`. The command works only on the computer that runs the app.

## Live view

**Live** is off by default. Use the **Live** button to turn it on, for a period of 24 hours or less that ends now.

The page then works like a stock market screen:

- **Ticker:** the busiest repos, with PRs per hour and the change from the period before.
- **Pace line:** merged PRs per hour over time. It is green when the pace went up, and red when it went down.
- **Live tape:** each PR that opens, merges or closes. New rows flash.

## GitHub quota

GitHub gives 5,000 points per hour, and all your tools share them. The app protects them:

- One request checks 100 repos for changes. Only changed repos get a full read.
- The app checks every 30 seconds while the live view is on and visible, and every 5 minutes at other times.
- Live checks use at most 600 points per hour. When checks cost more, the time between them grows. The first sync of a new repo and the read of old timelines are extra, and occur once. The repo list is also extra, about 40 points per hour.
- The app uses GraphQL first. When fewer than 1,000 GraphQL points remain, it switches to REST. After the reset, it goes back.
- With REST, the app asks only for changes, and GitHub does not count an answer without changes. CI and conflict states wait for GraphQL.
- The app waits when both quotas are low, or when GitHub asks it to wait. It starts again at the time that GitHub gives.

The two meters at the top show what is left for all your tools. GitHub counts GraphQL and REST separately. It can also keep more than one counter for the same account, and each request goes to one of them. The app shows the lowest one that it knows. The graph **GitHub quota used by all your tools** shows both over time, and warns when a quota runs out before its reset. It has data from the time that version 0.6.0 started.

## Demo

You need [Rust](https://rustup.rs). The demo has invented data, and needs no token.

```sh
cargo run --release -- --demo --port 4880   # http://localhost:4880
```

## Run

You need a GitHub token that can read your repos. The app only reads from GitHub.

### With Docker

Coming from version 0.9 (named repo-pace)? Copy your data first, before you start the new container. The new image does not read the old volume:

```sh
docker rm -f repo-pace
docker run --rm -v repo-pace:/from -v mergefloor:/to alpine sh -c \
  'cp /from/repo-pace.db* /to/ && for f in /to/repo-pace.db*; do mv "$f" "/to/mergefloor.db${f#/to/repo-pace.db}"; done && chown -R 1000:1000 /to'
```

Then build and start the new container:

```sh
docker build -t mergefloor .
docker run -d --name mergefloor --restart unless-stopped \
  -e GITHUB_TOKEN="$(gh auth token)" \
  -p 127.0.0.1:4870:4870 -v mergefloor:/data mergefloor
```

Then open http://localhost:4870 and click **Choose repos**.

### With Rust

You need [Rust](https://rustup.rs), and a `gh` login or `GITHUB_TOKEN`. The page and the database engine are in one binary.

```sh
cargo run --release        # http://localhost:4870
cargo test --workspace --exclude mergefloor-hosted
```

### As a service on a Mac

```sh
scripts/install-launchd.sh
```

The script builds the binary, starts the server at login and restarts it after a crash. To update, run `git pull`, then run the script again.
The log is `~/Library/Logs/mergefloor.log`.

## Security

The page has no login, and it shows data from your private repos. By default, only your own machine can open it.
Do not open the port to a network. For access from other devices, use a proxy with a login, and add its host name to `ALLOWED_HOSTS`.

## How it works

- The server is written in Rust. It reads PRs from the GitHub GraphQL API and keeps them in SQLite. It pushes a message to the page when data changes.
- `crates/core` has the calculations and the store, `crates/github` reads GitHub, `crates/server` is the binary, and `crates/hosted` is the Cloudflare Worker of app.mergefloor.com.
- The first start after version 0.10 takes over the data of the older version. The old tables stay in the file.
- The first sync gets two years of PRs and all open PRs. Later syncs check 100 repos per request, and read only the repos and PRs that changed.
- The GitHub token stays in the server. The browser never gets it.

| Variable | Default | Use |
|---|---|---|
| `PORT` | `4870` | HTTP port |
| `HOST` | `127.0.0.1` | Listen address. See Security |
| `LIVE_SECONDS` | `30` | Shortest time between checks while the live view is on and visible |
| `HOURLY_BUDGET` | `600` | Most GitHub points per hour for live checks |
| `DB_PATH` | `~/.local/share/mergefloor/mergefloor.db` | Database file. If only the old `~/.local/share/repo-pace/repo-pace.db` exists, the app keeps using it until you move it. Move `repo-pace.db` with its `-wal` and `-shm` files, while the app is stopped |
| `ALLOWED_HOSTS` | none | More host names, comma-separated, for a proxy such as `tailscale serve` |
| `GITHUB_TOKEN` | from `gh auth token` | GitHub token |

## License

[FSL-1.1-ALv2](LICENSE.md). This is a source available license. It is not an open source license.

You can use, copy, change and self-host the code. You can use it inside a company. You can use it for non-commercial teaching and non-commercial research.

You cannot make MergeFloor available to others in a commercial product or service that competes with it. A product or service competes when it:

- replaces MergeFloor,
- replaces another product or service of ours that uses MergeFloor, if that product or service already exists when the version is released, or
- does the same, or nearly the same, as MergeFloor.

Each version becomes Apache 2.0 two years after its release. Versions before this change stay under MIT.
