# Health Connect import (2026-12-23)

Status: approved by the user. Steps 1 to 3 of the build order (core, Android reader, Records) are built and tested with invented data. Also tried on an Android 15 emulator with the real Health Connect and invented values. **Not yet tried on a real phone.**

Chosen by the user: save small daily summaries, and read detailed data from the phone's health store only while it is on the screen. Android first; Apple Health follows with the same core code.

## What version 1 does

| Metric | Saved each day | Detail, read live and never saved |
| --- | --- | --- |
| Steps | `DailySummary`, total | Steps per hour |
| Sleep | `DailySummary`, total minutes asleep | Sessions and their stages |
| Resting heart rate | `DailySummary`, average, minimum, maximum | That day's readings |
| Weight | `Measurement`: the first reading of the day | None |

- **Weight is a `Measurement`**, because it is a real reading with a time. It then sits beside weights typed by hand. One a day is enough, and avoids copies when two apps report the same weighing.
- **Today is never saved.** A day is saved once it is over, because every change adds a version that is kept (rule 1).
- **Not included:** writing to Health Connect, background import, raw chunks, workouts, routes, continuous heart rate, blood pressure, glucose, medical records, vendor scores.

## Flow

Kept as small as docs/simple-app.md asks: one entry in Settings, one group in Records, nothing on Home and no notifications.

1. **Settings > Health Connect** has one switch, off by default. It is hidden when `getSdkStatus` says unavailable, and offers the Play Store when the provider is missing or too old.
2. Turning it on shows one short page: "Anamnesis reads your steps, sleep, resting pulse and weight, and keeps one value a day. Only you can read them." Only when an agent can already read `general`, it adds: "These agents will see them too", with their names.
3. Then Android's own permission screen, where the user picks what to share. We do not ask the same thing twice. Import whatever was allowed.
4. The first import covers the last 30 days. Later ones run by themselves when the app opens, at most once an hour. Below the switch: "Last updated today, 9:12", or one sentence that says what is wrong and one button that fixes it.
5. Turning it off stops the import and keeps the saved values. Signing out clears the setting and all local import state.

**No background permission is needed.** By default an app can read back to 30 days before its first permission was granted, and that start does not move forward. Opening the app after two months still finds those two months, as long as the source kept them. A reinstall resets the start.

## Samsung Health and Google Health

Both write to Health Connect, so the same import reads them (checked in their own help pages on 2026-12-25). Google Health is the Fitbit app under its new name.

| App | Writes | To turn it on |
| --- | --- | --- |
| [Samsung Health](https://developer.samsung.com/health/blog/en/accessing-samsung-health-data-through-health-connect) | Steps, sleep, weight. Resting pulse is not on its list | Settings > Health Connect |
| [Google Health](https://support.google.com/googlehealth/answer/14506680) | Steps, sleep, weight, resting pulse | Connections > Partner apps > Sync your favorite health apps |

- **What the app adds:** the page before Android's own shows how to turn this on for each of the two that is on the phone, with a button that opens it. When everything was read and no finished day has a value, Settings and the charts say so and lead to that page.
- **No direct connection.** Samsung's own SDK needs an approval as a partner. The Google Health API reads from Google's cloud, and all of its scopes need a security review. Both would give the same daily values.
- **Not known:** whether either app writes the days before its sharing was turned on. Neither page says.

## Apple Health

The iPhone does the same with the same core calls, and with the rules on this page. Built and tested with invented values. **HealthKit itself has not answered it yet**, neither on a simulator nor on an iPhone. What differs:

- **Permission.** Apple tells an app only whether its page was shown, never what the user allowed. Without permission everything is empty. So the app never says "not allowed". When no finished day has come it says that this may be the reason, and where to look. The settings also show the day of the newest value, which stops when access is taken away.
- **Steps:** `HKStatisticsCollectionQueryDescriptor`, `cumulativeSum`, by local day. The store counts once what iPhone and Watch both noticed.
- **Sleep:** there is no total to ask for. All stretches asleep of one app are joined, so that overlaps count once, and cut at 18:00. Lying awake or only in bed does not count. The app is chosen as for the resting pulse.
- **Source names** can be "Anna's Apple Watch", so they are never read. The id of the app is used, and all of Apple's own devices count as "Apple Health".
- **Weight:** the time zone comes from `HKMetadataKeyTimeZone`, when the app that wrote it gave one.
- **Locked phone:** the store is closed then. The next opening goes on. A start in the background imports nothing.
- An iPad or a phone without Apple Health has no entry in Settings.

## Reading

| Metric | Health Connect call | Day |
| --- | --- | --- |
| Steps | `aggregateGroupByPeriod`, `COUNT_TOTAL` | Midnight to midnight |
| Sleep | `aggregateGroupByPeriod`, `SLEEP_DURATION_TOTAL` | 18:00 to 18:00, named after the day it ends |
| Resting heart rate | `readRecords`, all pages, last 30 days; average, minimum and maximum of one source app | Midnight to midnight |
| Weight | `readRecords`, all pages | First reading of the local day, by the clock where it was measured |

- **Sleep** uses 18:00 so that a night is not cut at midnight. Someone who sleeps through 18:00 gets a split. Version 1 accepts this and says how the day is counted.
- **Overlapping sources (rule 15).** Health Connect removes duplicates only for activity and sleep, by the app order the user set there. For resting heart rate it mixes all apps, so we filter to one. The app picks the one with the most days in the last 30 and stays with it while it has data. There is no setting for it. A change applies to new days only.
- **Do not filter steps by app.** Since June 2026, steps counted by the phone itself have a device-specific source name that must not be hardcoded.
- **Late data.** Each import reads again from 7 days before the last imported day. No change tokens: they expire after 30 days and add state for no gain here.
- **Never before the start.** Nothing older than 30 days before the import was turned on is asked for. When access was taken away and given again, that start moves to the new day.
- **Limits.** Quotas exist but their numbers are not published. Read in ranges, not day by day. On a quota error, stop, keep what was saved, and try at the next opening.

## Saving

The app passes plain daily values to the core (`crates/client/src/import.rs`). Everything that decides what is written lives in Rust, so iOS gets the same behaviour.

```rust
/// The device that imports now, if any.
pub fn importer(&self) -> R<Option<Principal>>;
/// Makes this device the importer. Also after adding a metric or changing a source.
pub fn begin_import(&self, via: StreamVia, sources: Vec<ImportSource>) -> R<()>;
/// Saves finished days, all or none. Safe to repeat: an unchanged day writes nothing.
pub fn import_days(&self, via: StreamVia, days: Vec<ImportedDay>) -> R<ImportOutcome>;
```

For each metric and day:

| Already stored | Result |
| --- | --- |
| Nothing | Create |
| Imported, same values | Write nothing |
| Imported, different values | New version |
| Edited by the user, marked as an error, or deleted | Leave it alone, never create it again |
| Imported, but the source now has no data | Keep it. Data can vanish because of a lost permission or cleanup, not only a correction |

- **Finding the errors matters:** `list` returns only current facts, so the import must also look at records marked as errors. For permanent deletions, the core keeps a local list of skipped metric-days. A phone added after the deletion does not have that list.
- **Trips:** a day that was saved keeps its time zone when it is read again elsewhere, so a trip adds no versions.
- **Fields:** `collection: general`, `source.kind: device`, `time_zone` as first saved, `method` such as `health_connect_steps v1`. Units: `steps`, `min`, `/min`, `kg`.
- **Streams:** one per metric and source, with `via: health_connect` and `keep_raw_for_days: 0`, since no raw data is stored. Steps and sleep name Health Connect as the device, because the values are already merged. Resting heart rate names the chosen app.
- **Size:** about 1,500 records a year for all four metrics.

### One change to the shared model

`DailySummary.coverage` is a required 0 to 100, but Health Connect does not say how much of a day a device was worn. No steps can mean resting or a watch left on a table. Writing 100 would be a false claim, and a guess could mark good days as poor.

**Decided:** it is `Option<u8>`, where empty means "the source does not say". `has_low_coverage` is then false and the app shows no percentage. Comparisons show the number of days with data instead ("12 of 14 days"). This touches the core, FFI, both apps and the schema document, which the user edits.

### Two phones

Only one phone imports; otherwise both could write the same day while offline.

- Turning the import on writes a new version of each stream. The device that wrote the newest one is the importer.
- The other phone sees this after its next sync, stops, and says "Another phone imports now". Before taking over, the new phone says that another phone imports, and asks. Phones have no names (docs/accounts.md).
- If two summaries for one day still arrive, the phone that is no longer the importer marks its own as an error at its next sync. Until then the other phones warn about one of them; afterwards it stays only in the list of sync details.
- If both phones took over while offline, the one whose change reached the server first imports. The other sees a conflict on the stream; keeping its own version makes it the importer.
- Turning it on with nothing to import yet leaves the other phone in charge until there is a first value.
- When the importer loses access, nobody imports until a phone turns it on. After "Sign out everywhere else" a phone may come back with a new id. If its import was on, the app then asks once: "Import on this phone again?"

## Screens

- **Records > Steps, sleep and weight:** one more group, listed only when it has something. One simple chart for each metric, last 30 days or last year. Missing days are gaps, never zero or a joined line (rule 16).
- **Weights** from the import are listed only here and not under Results, which they would bury.
- **Answers:** Ask can use the saved values, for example "Did I sleep less after my dose changed?" It gives both averages with their number of days, and claims no cause.
- **Settings:** the one entry described above.

**Not in the first version, confirmed by the user on 2026-12-25:** live detail for a day (steps per hour, sleep stages). The user chose it on 2026-12-23, before the app was simplified. Nothing needs to be saved for it, so it can be added at any time.

## Privacy

- The server sees only ciphertext, but it can see that a few records arrive on most days. Each import is uploaded as one batch.
- Live detail stays in memory. It is not logged, cached, put in widgets or sent to the AI.
- The built-in AI and agents with access to `general` can read summaries (rule 17). Sleep times are never saved, only the total, because they show a daily routine.

## Android setup

- `androidx.health.connect:connect-client:1.1.0`, the latest stable version found. Our `minSdk` 29 and `compileSdk` 37 fit. Health Connect is built in from Android 14; older versions need its app.
- Permissions: `READ_STEPS`, `READ_SLEEP`, `READ_RESTING_HEART_RATE`, `READ_WEIGHT`, all under `android.permission.health.`. Check them before every read.
- A privacy screen opened from Health Connect: `ACTION_SHOW_PERMISSIONS_RATIONALE` up to Android 13, and an alias for `VIEW_PERMISSION_USAGE` with `HEALTH_PERMISSIONS` from 14.
- **Before release:** complete the Health apps form and Data safety section in Play Console, with a reason for each data type. The privacy policy must match the one in the app. **It does not exist yet.**
- Put Health Connect behind a small interface, as `EventStore` does for the calendar, so that the demo and tests use invented data.

## Build order

1. **Core:** optional coverage, `import_days`, importer rule, tests.
2. **Android reader:** permissions, settings, first and repeat import.
3. **Records:** the group with its charts. Live detail is left out of the first version.
4. **Older history**, as a separate choice with `READ_HEALTH_DATA_HISTORY`, up to 1 year.
5. **Apple Health** on the same core call. Built.

## Tests

- **Core:** a repeated import writes nothing; a late change adds one version; edited, wrong and deleted days stay that way; empty days create nothing; two importers settle on one.
- **Reader, with a fake store:** each permission missing, permission lost halfway, several pages, quota error, a night across midnight, clock changes, two apps with the same data.
- **On a real phone:** Android 13 with the separate app and Android 14 or later. Compare totals with the Health Connect app.
- **Settled on the emulator (Android 15):** `SLEEP_DURATION_TOTAL` leaves out time awake. A new import after moving the phone from GMT to New York changed no saved day. Steps over midnight are split between the two days. Steps and sleep count only the apps on Health Connect's own priority list; an app gets on it when it is allowed there by hand, not with `pm grant`.

## Decided by the user on 2026-12-23

1. `coverage` is optional.
2. Summaries go in `general`, with the agent notice above.
3. Version 1 imports when the app opens, not in the background.

## Sources

Read on 2026-12-23: [get started](https://developer.android.com/health-and-fitness/health-connect/get-started), [read data](https://developer.android.com/health-and-fitness/health-connect/read-data), [aggregate data](https://developer.android.com/health-and-fitness/health-connect/aggregate-data), [sync data](https://developer.android.com/health-and-fitness/health-connect/sync-data), [data types](https://developer.android.com/health-and-fitness/guides/health-connect/plan/data-types), [rate limits](https://developer.android.com/health-and-fitness/guides/health-connect/plan/rate-limiting), [Play declaration](https://developer.android.com/health-and-fitness/guides/health-connect/publish/declare-access), [releases](https://developer.android.com/jetpack/androidx/releases/health-connect).
