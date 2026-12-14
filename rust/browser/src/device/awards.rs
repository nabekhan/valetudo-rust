// Data from frontend/src/robot/res/StatisticsAchievements.ts, highest first.
use super::Award;
pub fn awards(kind: &str) -> &'static [Award] {
    match kind {
        "area" => &[
            Award {
                value: 25690000000000.0,
                title: "Saarland",
                description: "Ei jo.",
            },
            Award {
                value: 6927352751.7184,
                title: "Source Map",
                description: "You've cleaned more than the maximum playable area of a full Source Engine (Half-Life 2) map",
            },
            Award {
                value: 500000000.0,
                title: "Leipziger Messe",
                description: "You've cleaned more than the whole CCCongress: Leipziger Messe",
            },
            Award {
                value: 432959546.9824,
                title: "GoldSrc Map",
                description: "You've cleaned more than the maximum playable area of a full GoldSrc (Half-Life 1) map",
            },
            Award {
                value: 360000000.0,
                title: "CCH (Again)",
                description: "You've cleaned more than the whole CCCongress: Congress Center Hamburg (post 2022)",
            },
            Award {
                value: 240000000.0,
                title: "CCH",
                description: "You've cleaned more than the whole CCCongress: Congress Center Hamburg (pre 2021)",
            },
            Award {
                value: 100000000.0,
                title: "bcc",
                description: "You've cleaned more than the whole CCCongress: bcc Berlin Congress Center",
            },
            Award {
                value: 1620000.0,
                title: "Sports",
                description: "You've cleaned more than an entire volleyball court",
            },
            Award {
                value: 700000.0,
                title: "Breathe",
                description: "You've cleaned more than the approximate surface area of a human lung",
            },
            Award {
                value: 10000.0,
                title: "Metric",
                description: "You've cleaned more than the area of an entire A0 paper",
            },
        ],
        "time" => &[
            Award {
                value: 5.2701192e+41,
                title: "Proton Decay",
                description: "50% of all matter in the universe might've already decayed into energy",
            },
            Award {
                value: 2592000.0,
                title: "Subscription",
                description: "One entire month of continuous cleaning",
            },
            Award {
                value: 604800.0,
                title: "A week",
                description: "More than an entire week of continuous cleaning",
            },
            Award {
                value: 393840.0,
                title: "Desolation",
                description: "More than the time it took the Apollo 11 mission from liftoff to man setting foot on the moon",
            },
            Award {
                value: 86400.0,
                title: "A day",
                description: "More than an entire day of continuous cleaning",
            },
            Award {
                value: 3600.0,
                title: "An hour",
                description: "More than an entire hour of continuous cleaning",
            },
        ],
        "count" => &[
            Award {
                value: 6.02214076e+23,
                title: "1 Mole",
                description: "The SI base unit for \"amount of substance\"",
            },
            Award {
                value: 1337.0,
                title: "1337",
                description: "r0b0t v4cuum h4x0r",
            },
            Award {
                value: 1024.0,
                title: "2^10",
                description: "The true size of 1k",
            },
            Award {
                value: 1000.0,
                title: "1k",
                description: "1000 cleanups",
            },
            Award {
                value: 512.0,
                title: "1 Block",
                description: "Make sure to align your partitions",
            },
            Award {
                value: 365.0,
                title: "Daily Driver",
                description: "One year of daily cleanups",
            },
            Award {
                value: 256.0,
                title: "1 byte",
                description: "The cleanup count has exceeded the limit of what can be stored in a single byte",
            },
            Award {
                value: 64.0,
                title: "Y2K38 Compliant",
                description: "Enough bits to survive the next extinction event",
            },
            Award {
                value: 10.0,
                title: "Baby steps",
                description: "Your robot has done its first 10 cleanups",
            },
        ],
        _ => &[],
    }
}
