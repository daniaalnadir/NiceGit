#!/bin/bash
# Creates the demo repository the website and README screenshots show: a small weather app with
# several authors, merged and open feature branches, tags, a remote, two coding-agent worktrees
# with work in progress, a stash, and staged and unstaged changes. Commit dates are spread over
# the weeks before today, so the graph's dates read naturally.
# Usage: website-demo-repository.sh <folder>; the repository is made in <folder>/Weather. Render with
# the ignored `website_screenshots` and `readme_screenshot` tests in ui_screenshots.rs.
# (scripts/demo-repository.sh is the smaller one CI's smoke tests use.)
set -euo pipefail

base="${1:?Usage: website-demo-repository.sh <folder>}"
target="$base/Weather"
remote="$base/Weather.remote.git"
rm -rf "$target" "$remote"
mkdir -p "$target"
cd "$target"

git init -q -b main
git config user.name "Ada Park"
git config user.email "ada@example.invalid"
git config commit.gpgsign false
git config tag.gpgsign false
git config core.autocrlf false

now=$(date +%s)
# The number of hours before now the next commit is dated; each commit moves it closer.
hours=396

# commit <author> <hours to step forward> <message>
commit() {
    hours=$((hours - $2))
    local when=$((now - hours * 3600))
    GIT_AUTHOR_DATE="@$when" GIT_COMMITTER_DATE="@$when" \
        git -c user.name="$1" -c user.email="$(echo "$1" | tr 'A-Z ' 'a-z.')@example.invalid" commit -q -m "$3"
}

# merge <author> <hours> <branch> <message>
merge() {
    hours=$((hours - $2))
    local when=$((now - hours * 3600))
    GIT_AUTHOR_DATE="@$when" GIT_COMMITTER_DATE="@$when" \
        git -c user.name="$1" -c user.email="$(echo "$1" | tr 'A-Z ' 'a-z.')@example.invalid" merge -q --no-ff "$3" -m "$4"
}

mkdir -p App Core Tests
printf '.claude/\n.codex/\n.DS_Store\n' > .gitignore
printf '# Weather\n\nA calm forecast app for iPhone and Mac.\n' > README.md
printf 'struct Forecast {\n    let high: Int\n    let low: Int\n}\n' > Core/Forecast.swift
git add -A && commit "Ada Park" 0 "Create the Weather app"
cat > App/TodayView.swift <<'SWIFT'
import SwiftUI

struct TodayView: View {
    let forecast: Forecast

    var body: some View {
        VStack(alignment: .leading) {
            Text("Today")
                .font(.headline)
            Text("High \(forecast.high)°, low \(forecast.low)°")
            Text("Sunny")
                .foregroundStyle(.secondary)
        }
        .padding()
    }
}
SWIFT
git add -A && commit "Sam Rivera" 30 "Show today's forecast"
printf 'func search(_ query: String) {}\n' > App/Search.swift
git add -A && commit "Lee Chen" 26 "Add location search"
printf 'final class ForecastTests {}\n' > Tests/ForecastTests.swift
git add -A && commit "Priya Shah" 20 "Test the forecast parser"
git tag v1.0.0

git switch -q -c feature/radar-map
printf 'func radar() {}\n' > App/Radar.swift
git add -A && commit "Lee Chen" 18 "Draw the radar map"
printf 'func rain() {}\n' >> App/Radar.swift
git add -A && commit "Lee Chen" 22 "Animate rain over the last hour"
git switch -q main
printf 'func convert(_ c: Double) -> Double { c * 9 / 5 + 32 }\n' > Core/Units.swift
git add -A && commit "Sam Rivera" 6 "Convert wind speeds correctly"
printf '\nTemperatures in Celsius and Fahrenheit.\n' >> README.md
git add -A && commit "Ada Park" 20 "Polish the today card"
merge "Ada Park" 14 feature/radar-map "Merge the radar map"
printf 'func legend() {}\n' >> App/Radar.swift
git add -A && commit "Priya Shah" 16 "Add a legend to the radar"
git tag v1.1.0

git switch -q -c feature/severe-alerts
printf 'struct Alert { let title: String }\n' > Core/Alerts.swift
git add -A && commit "Priya Shah" 20 "Read severe weather alerts"
printf 'func banner(_ alert: Alert) {}\n' > App/AlertBanner.swift
git add -A && commit "Priya Shah" 18 "Show alerts as a banner"
git switch -q main
printf 'func sunrise() {}\n' > App/Sunrise.swift
git add -A && commit "Sam Rivera" 10 "Add sunrise and sunset times"
git switch -q feature/severe-alerts
printf 'func notify(_ alert: Alert) {}\n' >> App/AlertBanner.swift
git add -A && commit "Lee Chen" 16 "Notify when an alert starts"
git switch -q main
merge "Ada Park" 20 feature/severe-alerts "Merge severe weather alerts"
printf 'final class AlertTests {}\n' > Tests/AlertTests.swift
git add -A && commit "Priya Shah" 14 "Test alert parsing"
git tag v1.2.0

git switch -q -c fix/wind-units
printf 'func knots(_ ms: Double) -> Double { ms * 1.944 }\n' >> Core/Units.swift
git add -A && commit "Sam Rivera" 18 "Offer wind speed in knots"
git switch -q main
merge "Ada Park" 12 fix/wind-units "Merge wind speed units"
printf 'func pollen() {}\n' > App/Pollen.swift
git add -A && commit "Lee Chen" 20 "Show today's pollen count"
printf '\nPollen counts where available.\n' >> README.md
git add -A && commit "Ada Park" 12 "Mention pollen in the readme"
git tag v1.3.0

git switch -q -c feature/hourly-forecast
printf 'func hourly() -> [Int] { [] }\n' > App/HourlyView.swift
git add -A && commit "Ada Park" 16 "Add the hourly forecast strip"
printf '// Grouped by day.\n' >> App/HourlyView.swift
git add -A && commit "Sam Rivera" 14 "Group hours by day"
git switch -q main
printf 'func moonPhase() {}\n' > App/Moon.swift
git add -A && commit "Priya Shah" 10 "Show the phase of the moon"
git switch -q feature/hourly-forecast
printf '// Highlight the current hour.\n' >> App/HourlyView.swift
git add -A && commit "Ada Park" 12 "Highlight the current hour"
git switch -q main

git init -q --bare "$remote"
git remote add origin "$remote"
git push -q -u origin main feature/hourly-forecast 2>/dev/null
git push -q origin v1.0.0 v1.1.0 v1.2.0 v1.3.0 2>/dev/null
git branch -q --set-upstream-to=origin/feature/hourly-forecast feature/hourly-forecast

# One local commit not yet pushed.
printf 'func feelsLike() {}\n' >> Core/Forecast.swift
git add -A && commit "Ada Park" 8 "Add a feels-like temperature"

# Records an agent's task beside its worktree, as NiceGit's Agents window does when it starts one.
# Arguments: worktree folder, agent id, hours ago, task.
record_task() {
    local admin started task
    admin=$(git -C "$1" rev-parse --path-format=absolute --git-dir)
    started=$(( $(date +%s) - $3 * 3600 ))
    task=$(printf '%s' "$4" | sed 's/\\/\\\\/g; s/"/\\"/g')
    printf '{"version":1,"agent":"%s","task":"%s","base_branch":"main","base_commit":"%s","started_at":%s}' \
        "$2" "$task" "$(git rev-parse main)" "$started" > "$admin/nicegit-agent.json"
}

# Two coding agents at work in their own worktrees.
git worktree add -q -b agent/air-quality .claude/worktrees/air-quality main
record_task .claude/worktrees/air-quality claude 3 "Show the air quality index on the Today screen, with a test for the colour bands"
git worktree lock --reason "claude agent agent-4c1e (pid 51234)" .claude/worktrees/air-quality
(
    cd .claude/worktrees/air-quality
    printf 'struct AirQuality { let index: Int }\n' > Core/AirQuality.swift
    git add -A && commit "Ada Park" 3 "Read the air quality index"
    printf 'func airQualityCard() {}\n' > App/AirQualityCard.swift
    printf 'final class AirQualityTests {}\n' > Tests/AirQualityTests.swift
)
git worktree add -q -b agent/home-widget .codex/worktrees/home-widget main
record_task .codex/worktrees/home-widget codex 2 "Add a home screen widget in small and medium sizes"
(
    cd .codex/worktrees/home-widget
    printf 'func widget() {}\n' > App/Widget.swift
    git add -A && commit "Sam Rivera" 2 "Add a home screen widget"
    printf '// Small and medium sizes.\n' >> App/Widget.swift
)

# A stash, then work in progress: one staged change and two unstaged ones.
echo "darker cards" > theme.tmp
git stash push -q -u -m "Try a darker card style" -- theme.tmp
printf '// Metric by default.\n' >> Core/Units.swift
git add Core/Units.swift
printf 'func settings() {}\n' > App/SettingsView.swift
cat > App/TodayView.swift <<'SWIFT'
import SwiftUI

struct TodayView: View {
    let forecast: Forecast
    var showsFeelsLike = true

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label("Today", systemImage: forecast.symbol)
                .font(.title3.weight(.semibold))
            Text("High \(forecast.high)°, low \(forecast.low)°")
            if showsFeelsLike {
                Text("Feels like \(forecast.feelsLike)°")
            }
            Text(forecast.summary)
                .foregroundStyle(.secondary)
        }
        .padding()
    }
}
SWIFT
echo "$target"
