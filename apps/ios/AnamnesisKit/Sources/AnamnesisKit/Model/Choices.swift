import AnamnesisCore
import Foundation

/// A core choice with its order in pickers and its plain-English name.
public protocol Choice: Hashable, Sendable {
    static var choices: [Self] { get }
    var label: LocalizedStringResource { get }
}

public extension Choice {
    var name: String { String(localized: label) }
}

extension RecordCollection: Choice {
    public static let choices: [RecordCollection] = [.general, .sensitive, .wearableRaw]
    public var label: LocalizedStringResource {
        switch self {
        case .general: "General"
        case .sensitive: "Sensitive"
        case .wearableRaw: "Raw wearable readings"
        }
    }
}

extension Precision: Choice {
    public static let choices: [Precision] = [.minute, .day, .month, .season, .year, .unknown]
    public var label: LocalizedStringResource {
        switch self {
        case .minute: "Date and time"
        case .day: "Day"
        case .month: "Month"
        case .season: "Season"
        case .year: "Year"
        case .unknown: "Not known"
        }
    }
}

extension AnamnesisCore.Comparator: Choice {
    public static let choices: [AnamnesisCore.Comparator] = [.less, .lessOrEqual, .greater, .greaterOrEqual]
    public var label: LocalizedStringResource {
        switch self {
        case .less: "Less than"
        case .lessOrEqual: "At most"
        case .greater: "More than"
        case .greaterOrEqual: "At least"
        }
    }
}

extension ProductForm: Choice {
    public static let choices: [ProductForm] = [.tablet, .capsule, .liquid, .injection, .cream, .inhaler, .drops, .patch, .other]
    public var label: LocalizedStringResource {
        switch self {
        case .tablet: "Tablet"
        case .capsule: "Capsule"
        case .liquid: "Liquid"
        case .injection: "Injection"
        case .cream: "Cream"
        case .inhaler: "Inhaler"
        case .drops: "Drops"
        case .patch: "Patch"
        case .other: "Other"
        }
    }
}

extension ProductCategory: Choice {
    public static let choices: [ProductCategory] = [.prescription, .overTheCounter, .supplement, .unknown]
    public var label: LocalizedStringResource {
        switch self {
        case .prescription: "Prescription"
        case .overTheCounter: "Over the counter"
        case .supplement: "Supplement"
        case .unknown: "Not known"
        }
    }
}

extension RegimenChange: Choice {
    public static let choices: [RegimenChange] = [.start, .increase, .decrease, .switchProduct, .reschedule, .pause, .resume, .stop]
    public var label: LocalizedStringResource {
        switch self {
        case .start: "Started"
        case .increase: "Dose increased"
        case .decrease: "Dose lowered"
        case .switchProduct: "Product switched"
        case .reschedule: "Times changed"
        case .pause: "Paused"
        case .resume: "Resumed"
        case .stop: "Stopped"
        }
    }
}

extension Meal: Choice {
    public static let choices: [Meal] = [.breakfast, .lunch, .dinner, .bedtime]
    public var label: LocalizedStringResource {
        switch self {
        case .breakfast: "Breakfast"
        case .lunch: "Lunch"
        case .dinner: "Dinner"
        case .bedtime: "Bedtime"
        }
    }
}

extension Weekday: Choice {
    public static let choices: [Weekday] = [.monday, .tuesday, .wednesday, .thursday, .friday, .saturday, .sunday]
    public var label: LocalizedStringResource {
        switch self {
        case .monday: "Monday"
        case .tuesday: "Tuesday"
        case .wednesday: "Wednesday"
        case .thursday: "Thursday"
        case .friday: "Friday"
        case .saturday: "Saturday"
        case .sunday: "Sunday"
        }
    }
}

extension IntakeStatus: Choice {
    public static let choices: [IntakeStatus] = [.taken, .partlyTaken, .skipped]
    public var label: LocalizedStringResource {
        switch self {
        case .taken: "Taken"
        case .partlyTaken: "Partly taken"
        case .skipped: "Skipped"
        }
    }
}

extension IntakeEffect: Choice {
    public static let choices: [IntakeEffect] = [.helped, .noChange, .worse, .unsure]
    public var label: LocalizedStringResource {
        switch self {
        case .helped: "It helped"
        case .noChange: "No change"
        case .worse: "It felt worse"
        case .unsure: "Not sure"
        }
    }
}

extension ProviderKind: Choice {
    public static let choices: [ProviderKind] = [.clinician, .clinic, .lab, .pharmacy]
    public var label: LocalizedStringResource {
        switch self {
        case .clinician: "Doctor or clinician"
        case .clinic: "Clinic or hospital"
        case .lab: "Lab"
        case .pharmacy: "Pharmacy"
        }
    }
}

extension AppointmentKind: Choice {
    public static let choices: [AppointmentKind] = [.consultation, .followUp, .test, .procedure, .vaccination]
    public var label: LocalizedStringResource {
        switch self {
        case .consultation: "Consultation"
        case .followUp: "Follow-up"
        case .test: "Test"
        case .procedure: "Procedure"
        case .vaccination: "Vaccination"
        }
    }
}

extension AppointmentStatus: Choice {
    public static let choices: [AppointmentStatus] = [.toBook, .booked, .done, .cancelled, .missed]
    public var label: LocalizedStringResource {
        switch self {
        case .toBook: "To book"
        case .booked: "Booked"
        case .done: "Done"
        case .cancelled: "Cancelled"
        case .missed: "Missed"
        }
    }
}

extension VisitMode: Choice {
    public static let choices: [VisitMode] = [.inPerson, .video, .phone, .message, .emergency, .hospitalStay]
    public var label: LocalizedStringResource {
        switch self {
        case .inPerson: "In person"
        case .video: "Video"
        case .phone: "Phone"
        case .message: "Messages"
        case .emergency: "Emergency"
        case .hospitalStay: "Hospital stay"
        }
    }
}

extension RecommendationKind: Choice {
    public static let choices: [RecommendationKind] = [.medicine, .test, .referral, .procedure, .lifestyle, .monitoring, .avoid, .returnIf]
    public var label: LocalizedStringResource {
        switch self {
        case .medicine: "Medicine"
        case .test: "Test"
        case .referral: "Referral"
        case .procedure: "Procedure"
        case .lifestyle: "Daily habits"
        case .monitoring: "Keep an eye on"
        case .avoid: "Avoid"
        case .returnIf: "Come back if"
        }
    }
}

extension RecommendationStatus: Choice {
    public static let choices: [RecommendationStatus] = [.open, .planned, .done, .declined, .replaced]
    public var label: LocalizedStringResource {
        switch self {
        case .open: "Open"
        case .planned: "Planned"
        case .done: "Done"
        case .declined: "Declined"
        case .replaced: "Replaced"
        }
    }
}

extension ReactionKind: Choice {
    public static let choices: [ReactionKind] = [.allergy, .intolerance, .sideEffect]
    public var label: LocalizedStringResource {
        switch self {
        case .allergy: "Allergy"
        case .intolerance: "Intolerance"
        case .sideEffect: "Side effect"
        }
    }
}

extension Severity: Choice {
    public static let choices: [Severity] = [.mild, .moderate, .severe, .lifeThreatening, .unknown]
    public var label: LocalizedStringResource {
        switch self {
        case .mild: "Mild"
        case .moderate: "Moderate"
        case .severe: "Severe"
        case .lifeThreatening: "Life-threatening"
        case .unknown: "Not known"
        }
    }
}

extension Certainty: Choice {
    public static let choices: [Certainty] = [.suspected, .confirmed, .refuted, .unknown]
    public var label: LocalizedStringResource {
        switch self {
        case .suspected: "Suspected"
        case .confirmed: "Confirmed"
        case .refuted: "Ruled out"
        case .unknown: "Not stated"
        }
    }
}

extension ActiveStatus: Choice {
    public static let choices: [ActiveStatus] = [.active, .inactive, .unknown]
    public var label: LocalizedStringResource {
        switch self {
        case .active: "Active"
        case .inactive: "No longer active"
        case .unknown: "Not known"
        }
    }
}

extension ConditionStatus: Choice {
    public static let choices: [ConditionStatus] = [.suspected, .active, .inRemission, .resolved, .ruledOut, .unknown]
    public var label: LocalizedStringResource {
        switch self {
        case .suspected: "Suspected"
        case .active: "Active"
        case .inRemission: "In remission"
        case .resolved: "Resolved"
        case .ruledOut: "Ruled out"
        case .unknown: "Status unknown"
        }
    }
}

extension ResultFlag: Choice {
    public static let choices: [ResultFlag] = [.low, .normal, .high, .criticalLow, .criticalHigh, .abnormal]
    public var label: LocalizedStringResource {
        switch self {
        case .low: "Low"
        case .normal: "Normal"
        case .high: "High"
        case .criticalLow: "Critically low"
        case .criticalHigh: "Critically high"
        case .abnormal: "Abnormal"
        }
    }
}

extension Known: Choice {
    public static let choices: [Known] = [.present, .noneKnown, .notAsked, .declined]
    public var label: LocalizedStringResource {
        switch self {
        case .present: "Yes"
        case .noneKnown: "None known"
        case .notAsked: "Never asked"
        case .declined: "Prefer not to say"
        }
    }
}

extension RecordState: Choice {
    public static let choices: [RecordState] = [.proposed, .confirmed, .rejected, .enteredInError]
    public var label: LocalizedStringResource {
        switch self {
        case .proposed: "Waiting for you"
        case .confirmed: "Confirmed"
        case .rejected: "Rejected"
        case .enteredInError: "Marked as a mistake"
        }
    }
}

extension SourceKind: Choice {
    public static let choices: [SourceKind] = [.clinician, .myself, .document, .aiScan, .`import`, .device]
    public var label: LocalizedStringResource {
        switch self {
        case .clinician: "A clinician"
        case .myself: "You"
        case .document: "A document"
        case .aiScan: "Read from a scan"
        case .`import`: "Import"
        case .device: "A device"
        }
    }
}

extension CourseStatus: Choice {
    public static let choices: [CourseStatus] = [.planned, .active, .paused, .stopped, .unknown]
    public var label: LocalizedStringResource {
        switch self {
        case .planned: "Planned"
        case .active: "Taking"
        case .paused: "Paused"
        case .stopped: "Stopped"
        case .unknown: "Not sure"
        }
    }
}

extension DoseState: Choice {
    public static let choices: [DoseState] = [.upcoming, .notLogged, .taken, .partlyTaken, .skipped]
    public var label: LocalizedStringResource {
        switch self {
        case .upcoming: "Later"
        case .notLogged: "Not logged"
        case .taken: "Taken"
        case .partlyTaken: "Partly taken"
        case .skipped: "Skipped"
        }
    }
}

extension SessionKind: Choice {
    public static let choices: [SessionKind] = [.sleep, .workout, .ecg]
    public var label: LocalizedStringResource {
        switch self {
        case .sleep: "Sleep"
        case .workout: "Workout"
        case .ecg: "ECG"
        }
    }
}

extension StreamVia: Choice {
    public static let choices: [StreamVia] = [.healthConnect, .healthkit, .vendorApi, .file]
    public var label: LocalizedStringResource {
        switch self {
        case .healthConnect: "Health Connect"
        case .healthkit: "Apple Health"
        case .vendorApi: "Maker’s service"
        case .file: "File"
        }
    }
}

extension RecordKind: Choice {
    public static let choices: [RecordKind] = [
        .product, .course, .regimen, .intake, .provider, .appointment, .visit, .recommendation, .allergy, .condition, .symptom, .symptomEntry, .labResult, .measurement, .vaccination, .procedure, .imaging, .implant, .familyHistory, .habit, .sectionStatus, .document, .stream, .dailySummary, .session, .deviceAlert
    ]
    public var label: LocalizedStringResource {
        switch self {
        case .product: "Product"
        case .course: "Medicine"
        case .regimen: "Instructions"
        case .intake: "Intake"
        case .provider: "Doctor or place"
        case .appointment: "Appointment"
        case .visit: "Visit"
        case .recommendation: "Advice"
        case .allergy: "Allergy or bad reaction"
        case .condition: "Condition"
        case .symptom: "Symptom"
        case .symptomEntry: "Symptom entry"
        case .labResult: "Test result"
        case .measurement: "Measurement"
        case .vaccination: "Vaccination"
        case .procedure: "Procedure"
        case .imaging: "Imaging"
        case .implant: "Implant"
        case .familyHistory: "Family history"
        case .habit: "Habit"
        case .sectionStatus: "Section answer"
        case .document: "Document"
        case .stream: "Wearable source"
        case .dailySummary: "Daily summary"
        case .session: "Session"
        case .deviceAlert: "Device alert"
        }
    }
    /// For a title between two buttons.
    var shortName: String { self == .allergy ? String(localized: "Allergy") : name }
    public var plural: LocalizedStringResource {
        switch self {
        case .product: "Products"
        case .course: "Medicines"
        case .regimen: "Instructions"
        case .intake: "Intakes"
        case .provider: "Doctors and places"
        case .appointment: "Appointments"
        case .visit: "Visits"
        case .recommendation: "Advice"
        case .allergy: "Allergies and bad reactions"
        case .condition: "Conditions"
        case .symptom: "Symptoms"
        case .symptomEntry: "Symptom entries"
        case .labResult: "Test results"
        case .measurement: "Measurements"
        case .vaccination: "Vaccinations"
        case .procedure: "Procedures"
        case .imaging: "Imaging"
        case .implant: "Implants"
        case .familyHistory: "Family history"
        case .habit: "Habits"
        case .sectionStatus: "Section answers"
        case .document: "Documents"
        case .stream: "Wearable sources"
        case .dailySummary: "Daily summaries"
        case .session: "Sessions"
        case .deviceAlert: "Device alerts"
        }
    }
    var symbol: String {
        switch self {
        case .product: "pills"
        case .course: "pills"
        case .regimen: "list.bullet.clipboard"
        case .intake: "checkmark.circle"
        case .provider: "stethoscope"
        case .appointment: "calendar"
        case .visit: "person.2"
        case .recommendation: "text.bubble"
        case .allergy: "exclamationmark.triangle"
        case .condition: "heart.text.square"
        case .symptom: "waveform.path.ecg"
        case .symptomEntry: "square.and.pencil"
        case .labResult: "testtube.2"
        case .measurement: "ruler"
        case .vaccination: "syringe"
        case .procedure: "cross.case"
        case .imaging: "viewfinder"
        case .implant: "gearshape.2"
        case .familyHistory: "person.3"
        case .habit: "figure.walk"
        case .sectionStatus: "questionmark.circle"
        case .document: "doc.text"
        case .stream: "applewatch"
        case .dailySummary: "chart.bar"
        case .session: "bed.double"
        case .deviceAlert: "bell"
        }
    }
}
