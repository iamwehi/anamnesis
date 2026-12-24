# Personal health record schema

Dec 23, 2026 · @Ro

## Core model

The schema stores what was planned, what happened and what is true as separate records, then links them. That lets the app answer why a medicine changed, not only what it is now.

*Diagram: Plans and events are separate records, linked by the reason for each change (core model · plans, events and facts)*

+ PLANS: what should happen
  + Course and its regimens · One regimen per period: dose and schedule. · A change adds one and keeps the old one.
  + Recommendation · Advice, due date · and status
  + Appointment · Time, questions · to ask
+ EVENTS: what did happen
  + Intake · One-time intakes have no course
  + Visit · Who, when, what was said and decided
+ FACTS: what is true about the person
  + Allergies, conditions, symptoms, results, vaccinations, procedures, family history
+ Course and its regimens → Intake: followed, or not, by
+ Visit → Recommendation: gives
+ Appointment → Visit: becomes
+ Allergies, conditions, symptoms, results, vaccinations, procedures, family history → Course and its regimens: changed because of

Each change to a medicine points back to its cause, such as a side effect or a lab result, and to the visit where it was decided. Wearable readings sit beside these records as time series and are compared by date.

## Shared fields and types

Every record except a raw wearable chunk carries the same envelope, so history, sync and AI edits work the same way everywhere. A trailing `?` marks an optional field; `[]` marks a list.

### Record envelope

| Field | Type | Meaning |
| --- | --- | --- |
| `id` | ID | Random and permanent |
| `collection` | ID | Sharing group; each has its own encryption key. Defaults: `general`, `sensitive`, `wearable_raw` |
| `version` | integer | Goes up by one with every change |
| `previous` | ID? | The version this one replaces |
| `recorded_at` | timestamp | When it was entered, in UTC |
| `recorded_by` | device or AI ID | Who wrote this version |
| `source` | Source | Where the information came from |
| `state` | `proposed`, `confirmed`, `rejected`, `entered_in_error` | Only `confirmed` records count as fact |
| `documents` | ID\[\] | Scans or files that back it up |
| `note` | text? | Anything that fits nowhere else |

The time something *happened* is a separate field on each record. It often differs from `recorded_at` by years.

### Shared types

| Type | Contents | Why |
| --- | --- | --- |
| `FuzzyDate` | Start, end?, precision (`minute`, `day`, `month`, `season`, `year`, `unknown`), time zone? | People remember “spring 2019”, not a timestamp |
| `Quantity` | Decimal value, unit, comparator? (`<`, `>`) | Labs report “< 0.5”; floating point loses digits |
| `Code` | System, code, label | Links a term to a standard list |
| `Term` | Original text, language, codes\[\] | Keeps what the paper said, even when no code matches |
| `Source` | Kind (`clinician`, `self`, `document`, `ai_scan`, `import`, `device`), person?, confidence? | Separates a doctor’s statement from a guess |
| `Known` | `present`, `none_known`, `not_asked`, `declined` | “No allergies” and “never asked” are different facts |

## Medicines

Four records keep four questions apart: which box it is, why it is taken, what the current instructions are, and what was really taken.

### Product

The box in the user’s hand. Brands differ by country, so the active ingredient is what links them.

| Field | Type | Meaning |
| --- | --- | --- |
| `brand` | Term? | Name on the box |
| `ingredients` | list of Term + strength as Quantity | Active ingredients, coded when possible |
| `form` | `tablet`, `capsule`, `liquid`, `injection`, `cream`, `inhaler`, `drops`, `patch`, `other` | Physical form |
| `country` | country code? | Where it was sold |
| `category` | `prescription`, `over_the_counter`, `supplement`, `unknown` | How it is obtained |

### Course

One reason for taking one medicine, from start to stop. Whether it is active, paused or stopped is worked out from its regimens, never stored.

| Field | Type | Meaning |
| --- | --- | --- |
| `ingredients` | Term\[\] | The medicine, independent of brand |
| `reasons` | Condition or Symptom ID\[\] | What it treats |
| `started_by` | Provider ID? | Empty when self-started |
| `goal` | text? | “Three months, then review” |

### Regimen

The instructions during one period. A change in medicine always adds a regimen and never edits the old one.

| Field | Type | Meaning |
| --- | --- | --- |
| `course` | Course ID | The course it belongs to |
| `change` | `start`, `increase`, `decrease`, `switch_product`, `reschedule`, `pause`, `resume`, `stop` | What changed |
| `effective_from` | FuzzyDate | When it applies from; it ends when the next one begins |
| `product` | Product ID? | Empty for `pause` and `stop` |
| `dose` | Quantity? | Amount per intake |
| `route` | Term? | By mouth, on the skin, injected |
| `schedule` | Schedule? | See below |
| `instructions` | Term? | The exact words on the paper |
| `reason` | text? | Why it changed |
| `because_of` | ID\[\] | The side effect, result or symptom that led to it |
| `decided_by` | Provider ID, `self`, or `unknown` | Who decided |
| `decided_in` | Visit ID? | Where it was decided |

### Schedule

| Kind | Fields | Example |
| --- | --- | --- |
| `once` | time? | One tablet before a procedure |
| `daily` | times or meals | Morning and evening with food |
| `interval` | every N hours or days | Every 8 hours |
| `weekly` | days, times | Monday and Thursday |
| `cycle` | days on, days off | 21 on, 7 off |
| `steps` | list of dose + duration | A taper over three weeks |
| `as_needed` | condition, minimum gap?, daily maximum? | For pain, with the limit printed on the label |

Any schedule can carry an end: a date, a number of days or a number of doses.

### Intake

What happened. A one-time intake is simply an intake with no `course`.

| Field | Type | Meaning |
| --- | --- | --- |
| `product` | Product ID | What was taken |
| `course` | Course ID? | Empty for a one-time intake |
| `regimen` | Regimen ID? | The instructions in force |
| `planned_for` | timestamp? | Empty when unplanned |
| `happened_at` | FuzzyDate | When it was taken or skipped |
| `status` | `taken`, `partly_taken`, `skipped` | “Not logged” is calculated, never stored |
| `amount` | Quantity? | The amount really taken |
| `reason` | Term or Symptom ID? | Why it was taken or skipped |
| `effect` | `helped`, `no_change`, `worse`, `unsure`? | The user’s own view |

## Care

An appointment is a plan, a visit is what happened, and a recommendation is what the clinician asked for. Each can exist without the others.

### Provider

| Field | Type | Meaning |
| --- | --- | --- |
| `name` | text | Person or clinic |
| `kind` | `clinician`, `clinic`, `lab`, `pharmacy` | What it is |
| `specialty` | Term? | Cardiology, dentistry |
| `part_of` | Provider ID? | The clinic a doctor works at |
| `contact` | text? | Phone, address, link |
| `languages` | language codes\[\] | Useful across countries |

### Appointment

| Field | Type | Meaning |
| --- | --- | --- |
| `provider` | Provider ID? | Empty when not chosen yet |
| `kind` | `consultation`, `follow_up`, `test`, `procedure`, `vaccination` | What it is for |
| `planned_for` | FuzzyDate + time zone | “In March” is valid before a slot is booked |
| `status` | `to_book`, `booked`, `done`, `cancelled`, `missed` | Progress |
| `reasons` | Condition, Symptom or Recommendation ID\[\] | Why it exists |
| `preparation` | text\[\] | Fasting, documents to bring |
| `questions` | list of question + answer? | Prepared before, answered during |
| `visit` | Visit ID? | Set once it has happened |
| `replaces` | Appointment ID? | Keeps the trail when it is rescheduled |

### Visit

| Field | Type | Meaning |
| --- | --- | --- |
| `happened_at` | FuzzyDate | When |
| `provider` | Provider ID? | Who |
| `mode` | `in_person`, `video`, `phone`, `message`, `emergency`, `hospital_stay` | How |
| `ended_at` | FuzzyDate? | For hospital stays |
| `reasons` | Condition or Symptom ID\[\] | Why the person went |
| `summary` | Term? | What the clinician said or wrote |
| `diagnoses` | Condition ID\[\] | Made or changed at this visit |

Medicine changes, results and recommendations point to the visit. The visit does not list them, so nothing is stored twice.

### Recommendation

| Field | Type | Meaning |
| --- | --- | --- |
| `given_by` | Provider ID or `unknown` | Who recommended it |
| `given_in` | Visit ID? | Where |
| `kind` | `medicine`, `test`, `referral`, `procedure`, `lifestyle`, `monitoring`, `avoid`, `return_if` | What sort of advice |
| `text` | Term | The original words |
| `reasons` | Condition ID\[\] | What it is for |
| `due` | FuzzyDate? | “Repeat in six months” |
| `repeats` | Schedule? | “Every year” |
| `status` | `open`, `planned`, `done`, `declined`, `replaced` | What the user did with it |
| `status_reason` | text? | “Second doctor disagreed” |
| `acted_on_by` | ID\[\] | The course, appointment, result or procedure that plans or completes it |
| `conflicts_with` | Recommendation ID\[\] | Keeps both sides when two doctors disagree |

`return_if` holds warning signs a clinician named, such as “come back if the fever lasts three days”. The app shows them word for word and does not judge whether they apply.

## Health facts

These records describe the person, not the plan. Allergies matter most: they should be the first thing a new doctor or an AI reads.

| Record | Main fields | Notes |
| --- | --- | --- |
| Allergy or bad reaction | `substance`, `kind` (`allergy`, `intolerance`, `side_effect`), `reaction`, `severity`, `certainty`, `first_seen`, `status` | Point to the ingredient, not only the brand |
| Condition | `name`, `status` (`suspected`, `active`, `in_remission`, `resolved`, `ruled_out`, `unknown`), `began`, `ended`, `body_site`, `diagnosed_in` | Keep `ruled_out`, so nobody investigates it twice. `unknown` when a document does not say |
| Symptom | `name`, `began`, `ended`, `body_site`, `pattern`, `suspected_causes`, `check_in?` | The ongoing problem; severity is logged in symptom entries. A suspected cause can be an Intake or Course |
| Result | `test`, `value`, `reference_range`, `flag`, `taken_at`, `reported_at`, `lab`, `method`, `panel` | Store the lab’s own range; ranges differ between labs |
| Measurement | `kind`, `value`, `happened_at`, `device`, `context` | Weight, blood pressure, temperature |
| Vaccination | `vaccine`, `targets`, `dose_number`, `lot`, `given_at`, `given_by`, `country` | Travel and school forms ask for the lot |
| Procedure | `name`, `happened_at`, `provider`, `body_site`, `outcome`, `complications` | Surgery, dental work, endoscopy |
| Imaging | `kind`, `body_site`, `happened_at`, `report`, `conclusion`, `documents` | Link the report and the image files |
| Implant or device | `name`, `model`, `serial`, `placed_at`, `removed_at`, `body_site` | Asked about before an MRI |
| Family history | `relation`, `condition`, `age_at_onset`, `status` | No name needed |
| Habit | `kind`, `amount`, `from`, `until` | Smoking, alcohol, diet, exercise |
| Section status | `section`, `known`, `asked_at` | Records “no known allergies” explicitly |
| Document | `kind`, `issued_at`, `issuer`, `language`, `file_hash`, `pages`, `expires_at?` | Prescriptions, letters, insurance papers |

A result value can be a quantity, a code, text or a positive/negative answer. Several results from one sample share a `panel`.

### Symptom entry

One observation of a symptom. Ten migraines are one Symptom with ten entries, so the app can show how it changes over time.

| Field | Type | Meaning |
| --- | --- | --- |
| `symptom` | Symptom ID | What is being tracked |
| `happened_at` | FuzzyDate | When it was felt; can have an end |
| `severity` | 0–10? | 0 means checked and absent |
| `count` | integer? | For symptoms that are counted, such as coughing fits |
| `triggers` | Term\[\] | What the user thinks set it off |
| `related` | ID\[\] | Intakes or measurements linked to it |

`check_in` on the Symptom is an optional Schedule for reminders to log an entry. Charts can place entries beside medicine changes by date, but do not claim that the medicine was the cause.

## Wearables

Wearable readings are stored in encrypted daily chunks, with small summaries on top. One record per reading would be too heavy: a heart-rate value every 5 seconds is 17,280 readings a day.

At about 4 bytes each, that is roughly 25 MB a year for one metric before compression.

### Stream

One metric from one device. It holds the user’s choices about that data.

| Field | Type | Meaning |
| --- | --- | --- |
| `metric` | `heart_rate`, `resting_heart_rate`, `heart_rate_variability`, `blood_oxygen`, `steps`, `skin_temperature`, `glucose`, `vendor_score`, others | What is measured |
| `device` | maker, model, body position? | A wrist and a ring can disagree |
| `via` | `health_connect`, `healthkit`, `vendor_api`, `file` | How it arrives |
| `priority` | integer | Which device wins when two overlap |
| `keep_raw_for` | number of days or `forever` | When chunks are deleted; summaries stay |

### Chunk

The raw readings for one stream and one day.

| Field | Type | Meaning |
| --- | --- | --- |
| `stream` | Stream ID | Where it belongs |
| `day` | local date + time zone | The user’s day, also while travelling |
| `unit` | text | One unit for the whole chunk |
| `samples` | compressed columns: time offset, value | The readings |
| `source_ids` | ID\[\]? | Lets a later correction or deletion be matched |
| `revision` | integer | Goes up when the source changes that day |

### Daily summary

What charts, doctors and AIs normally use. It can always be recalculated while the chunk exists.

| Field | Type | Meaning |
| --- | --- | --- |
| `metric`, `day` | as above | What and when |
| `minimum`, `maximum`, `average`, `total` | Quantity? | Only those that make sense: a total for steps, not for heart rate |
| `coverage` | 0–100%? | How much of the day has data; empty when the source does not say |
| `streams` | Stream ID\[\] | Which devices were used |
| `method` | text + version | How it was calculated |

### Session and device alert

| Record | Main fields | Notes |
| --- | --- | --- |
| Session | `kind` (`sleep`, `workout`, `ecg`), `began`, `ended`, `segments`, `values`, `stream` | Sleep stages are the maker’s estimate |
| Device alert | `kind`, `happened_at`, `device`, `text` | Stores the device’s own words. It is not a Condition until a clinician confirms it |

### Linking to medicines

Readings are not linked to medicines by hand. The app compares periods instead, such as average resting heart rate in the two weeks before and after a regimen change. It shows the two values and their coverage, and does not claim that the medicine was the cause.

### Import

- **Android:** Health Connect returns [only the last 30 days](https://developer.android.com/health-and-fitness/health-connect/data-types) unless the user grants a separate history permission. Its [change tokens expire after 30 days](https://developer.android.com/health-and-fitness/health-connect/sync-data), so the app needs a re-read path.
- **iPhone:** HealthKit’s [anchored query](https://developer.apple.com/documentation/healthkit/hkanchoredobjectquery) reports both new and deleted samples since the last import.

## Rules

The core library enforces these rules for the app, the command line and every AI alike. A skill file or prompt cannot override them.

### History

1. Nothing is overwritten. A change creates a new version that names the one before it.
2. A mistake becomes `entered_in_error` and disappears from normal views. Permanent deletion is a separate action that only the user can take.
3. A write based on an old version is refused and shown as a conflict.
4. Two versions made offline are both kept until the user picks one.

### Medicines

5. A regimen with a dose has a unit. A missing or unreadable dose stays empty and is never guessed.
6. `once` allows one planned intake; anything more needs a new regimen.
7. The first regimen in a course is `start`. After `stop`, taking it again needs a new course.
8. `switch_product` with different active ingredients is refused, because that is a different course.
9. A planned time with no intake reads as “not logged”, never as “skipped”.

### Trust

10. An AI or a scan writes `proposed`. The user confirms every proposal on their own device.
11. A confirmed record made from a scan keeps its document and the original text.
12. Units are converted for display only; the stored value stays as written.
13. A summary says “unknown” when a section was never asked about. It never says “none”.

### Wearables

14. Raw chunks are the one exception to rule 1. When the source corrects a day, the chunk is replaced and its summary recalculated.
15. Overlapping devices are never added together. The stream with the higher priority wins for that period.
16. Missing data stays missing. A day with low coverage is marked and is never filled in.
17. An AI gets summaries by default. Raw chunks need separate permission.
18. Workout routes are not imported unless the user turns them on, because they reveal a home address.
19. Chunks are padded to fixed sizes before upload, so their size does not show how active a day was.

### Symptoms

20. A day with no entry reads as “not logged”, never as “no symptoms”. Only an entry with severity 0 says the symptom was absent.
21. Current, average and worst severity are calculated from the entries, never stored. An average shows how many days were logged.

## Worked example

This invented case covers four situations: a one-time pill, a dose change caused by a side effect, a recommendation and a planned appointment. “Medicine A” and “Medicine B” are made up.

```yaml
# 1. One-time intake: no course
- intake: i1
  product: medicine_b_tablet
  happened_at: 2026-03-02 21:00
  status: taken
  amount: 1 tablet
  reason: headache
  effect: helped

# 2. A visit starts a course
- visit: v1
  happened_at: 2026-03-10
  provider: dr_example
- course: c1
  ingredients: [medicine_a]
  reasons: [condition_x]
  started_by: dr_example
- regimen: r1
  course: c1
  change: start
  effective_from: 2026-03-11
  dose: 20 mg
  schedule: { kind: daily, times: [morning] }
  decided_in: v1

# 3. A side effect leads to a lower dose; r1 stays as it was
- symptom: s1
  name: dizziness
  began: 2026-03-14
  suspected_causes: [c1]
- visit: v2
  happened_at: 2026-03-20
  mode: phone
  provider: dr_example
- regimen: r2
  course: c1
  change: decrease
  effective_from: 2026-03-21
  dose: 10 mg
  schedule: { kind: daily, times: [morning] }
  because_of: [s1]
  decided_by: dr_example
  decided_in: v2

# 4. Advice becomes a planned appointment
- recommendation: rec1
  given_in: v2
  kind: test
  text: Repeat the blood test in three months
  due: 2026-06
  status: planned
  acted_on_by: [a1]
- appointment: a1
  kind: test
  planned_for: 2026-06
  status: to_book
  reasons: [rec1]
```

These records can answer questions such as “Why was my dose lowered?”, “What did I take in March?” and “Which advice is still open?”

## FHIR export

FHIR is a format for exporting and importing, not the storage model. It is HL7’s [standard for exchanging healthcare information](https://www.hl7.org/fhir/overview.html) and applies [however each system stores its data](https://www.healthit.gov/sites/default/files/2019-08/ONCFHIRFSWhatIsFHIR.pdf).

Three reasons to keep the two apart:

- **History:** the question here is why a dose changed. FHIR can carry that, but it takes several linked resources.
- **Size:** FHIR covers hospitals, orders and billing. A personal app needs a small part of it.
- **Stability:** FHIR has several releases in use, and each country adds its own profile. An internal model can stay still while exporters change.

The mapping below is a proposal and has not been run through a FHIR validator.

| Here | FHIR resource |
| --- | --- |
| Product | Medication |
| Course with its current regimen | [MedicationStatement](https://hl7.org/fhir/R4/MedicationStatement.html) |
| Regimen ordered by a clinician | MedicationRequest |
| Intake | MedicationAdministration when time and amount are known, otherwise MedicationStatement |
| Provider | Practitioner, Organization |
| Appointment | Appointment |
| Visit | Encounter |
| Recommendation | ServiceRequest or CarePlan |
| Allergy or bad reaction | AllergyIntolerance |
| Condition | Condition |
| Symptom, Symptom entry, Result, Measurement, Habit | Observation |
| Vaccination | Immunization |
| Procedure | Procedure |
| Imaging | ImagingStudy, DiagnosticReport |
| Implant or device | Device |
| Family history | FamilyMemberHistory |
| Document | DocumentReference |
| Source and version history | Provenance |
| Daily summary, Session, Device alert | Observation |
| Raw chunk | Not exported |

The first export target is the [International Patient Summary](https://hl7.org/fhir/uv/ips/en/Structure-of-the-International-Patient-Summary.html), a short FHIR document meant for a doctor in another country. It must cover allergies, medicines and problems, and it can say explicitly that nothing is known.

## Open decisions

- [ ] Which records ship in version 1? Suggested: medicines, care, allergies, conditions, symptoms, results and documents.
- [x] Which code list identifies active ingredients? Both: ATC is international but coarse; RxNorm is detailed but US-centred. `Term.codes` holds either or both.
- [x] Does one vault hold several family members from the start? No, accounts are individual.
- [x] Which collections exist by default? `general`, `sensitive` and `wearable_raw`. AI agents get no access to the last two unless the user grants it.
- [ ] Do mental health and reproductive health need their own records, or are conditions, visits and measurements enough?

* [ ] How long are raw wearable readings kept by default? Suggested: 90 days, with summaries kept forever.
* [ ] Which wearable metrics come first? Suggested: resting heart rate, sleep, steps and weight.
