# Changelog

## Unreleased

- Set a max for a value on the page. A red siren without sound shows each value that is over its max.

## 0.12.0

- The server is now one Rust binary. The page, its numbers and its settings stay the same. The first start takes over the data of the older version.
- `mergefloor --demo` replaces `pnpm demo`.
- The hosted version for app.mergefloor.com is a Cloudflare Worker with the same core. It has a sign-in with GitHub, and separate data for each account.

## 0.10.4

- CI scans the full Git history for secrets. Dependabot updates the dependencies once a week. The repository has `SECURITY.md`, `CONTRIBUTING.md` and this changelog.

## 0.10.3

- The dashboard calculation moved out of the server code. The page does not change.

## 0.10.2

- The Docker image carries `LICENSE.md`, and the README summarizes the license.

## 0.10.1

- New versions use the license FSL-1.1-ALv2. Versions before 0.10.1 stay under MIT.

## 0.10.0

- The app has the name MergeFloor. The Mac installer moves the data of the old `repo-pace` service.
- Docker users copy the old `repo-pace` volume once, with the steps in the README. The new image does not read it.
- `pnpm demo` starts the page with invented data.

## 0.9.0

- Copy buttons give an agent the path to a value.

## 0.8.0

- Median, p95 and p99 of the time from an issue to its merged pull request.
- The app follows all quota counters that GitHub reports.

## 0.7.0

- First public version: pace, production line, bottlenecks, focus areas, time spans, live view and quota graph.
