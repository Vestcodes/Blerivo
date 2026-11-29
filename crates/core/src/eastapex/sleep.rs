use super::{SleepNode, SleepRecord};
use crate::readings::{Measurement, Sample, SleepStage};

/// Records in upload order, each lasting until the next. Wake, REM, light and deep become samples; enter, quit
/// and the other nodes only end the stage before them. The last record has no end, so it yields none.
pub fn sleep_samples(records: &[SleepRecord]) -> Vec<Sample> {
    records
        .iter()
        .zip(records.iter().skip(1))
        .filter(|(record, next)| next.at > record.at)
        .filter_map(|(record, next)| {
            stage(record.node).map(|stage| Sample {
                start: record.at,
                end: next.at,
                measurement: Measurement::Sleep(stage),
            })
        })
        .collect()
}

fn stage(node: SleepNode) -> Option<SleepStage> {
    match node {
        SleepNode::Wake => Some(SleepStage::Awake),
        SleepNode::Rem => Some(SleepStage::Rem),
        SleepNode::Light => Some(SleepStage::Light),
        SleepNode::Deep => Some(SleepStage::Deep),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::UnixSeconds;

    const MIDNIGHT_IN_INDIA: u32 = 1_795_890_600;

    fn record(node: SleepNode, minutes: u32) -> SleepRecord {
        SleepRecord {
            at: UnixSeconds(MIDNIGHT_IN_INDIA + minutes * 60),
            node,
        }
    }

    fn sample(stage: SleepStage, start_minutes: u32, end_minutes: u32) -> Sample {
        Sample {
            start: UnixSeconds(MIDNIGHT_IN_INDIA + start_minutes * 60),
            end: UnixSeconds(MIDNIGHT_IN_INDIA + end_minutes * 60),
            measurement: Measurement::Sleep(stage),
        }
    }

    #[test]
    fn ends_each_stage_where_the_next_record_starts() {
        let records = [
            record(SleepNode::Light, 0),
            record(SleepNode::Deep, 30),
            record(SleepNode::Rem, 90),
            record(SleepNode::Wake, 120),
            record(SleepNode::Quit, 125),
        ];

        assert_eq!(
            sleep_samples(&records),
            vec![
                sample(SleepStage::Light, 0, 30),
                sample(SleepStage::Deep, 30, 90),
                sample(SleepStage::Rem, 90, 120),
                sample(SleepStage::Awake, 120, 125),
            ]
        );
    }

    #[test]
    fn starts_no_stage_at_markers_or_at_the_last_record() {
        let records = [
            record(SleepNode::Enter, 0),
            record(SleepNode::Light, 10),
            record(SleepNode::Quit, 40),
            record(SleepNode::Deep, 600),
        ];

        assert_eq!(
            sleep_samples(&records),
            vec![sample(SleepStage::Light, 10, 40)]
        );
    }

    #[test]
    fn skips_a_stage_that_ends_where_it_starts() {
        let records = [
            record(SleepNode::Light, 0),
            record(SleepNode::Deep, 0),
            record(SleepNode::Quit, 60),
        ];

        assert_eq!(
            sleep_samples(&records),
            vec![sample(SleepStage::Deep, 0, 60)]
        );
    }
}
