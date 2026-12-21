use super::*;

fn wanted(numbers: &[i64]) -> FxHashSet<i64> {
    numbers.iter().copied().collect()
}

#[test]
fn the_token_carries_pid_marker_and_element_id() {
    let token = token_bytes(4242, 0x0102_0304_0506_0708);
    assert_eq!(&token[0..4], &4242_i32.to_ne_bytes());
    assert_eq!(&token[4..8], &[0, 0, 0, 0]);
    assert_eq!(&token[8..12], &0x636f_636f_i32.to_ne_bytes());
    assert_eq!(&token[12..20], &0x0102_0304_0506_0708_u64.to_ne_bytes());
}

#[derive(Clone, Copy, Debug)]
enum Probe {
    Absent,
    Window(i64),
    NoElement,
    Stopped,
}

fn probe_reading(probe: Probe, id: u64) -> Result<IdReading<u64>, AdapterError> {
    match probe {
        Probe::Absent => Ok(IdReading::Absent),
        Probe::Window(number) => Ok(IdReading::Window(number, id)),
        Probe::NoElement => Err(AdapterError::new(ErrorCode::StaleRef, "no element")),
        Probe::Stopped => Err(AdapterError::timeout("app stopped answering")),
    }
}

#[test]
fn every_assignment_of_four_ids_keeps_the_scan_properties() {
    let kinds = [
        Probe::Absent,
        Probe::Window(7),
        Probe::Window(8),
        Probe::NoElement,
        Probe::Stopped,
    ];
    let wanted_sets = [wanted(&[]), wanted(&[7]), wanted(&[7, 8]), wanted(&[9])];
    let mut checked = 0;
    for code in 0..kinds.len().pow(4) {
        let layout: Vec<Probe> = (0..4)
            .map(|id| kinds[code / kinds.len().pow(id) % kinds.len()])
            .collect();
        for wanted in &wanted_sets {
            let found = scan(wanted, 4, |id| probe_reading(layout[id as usize], id));
            let mut expected = Vec::new();
            for (id, probe) in layout.iter().enumerate() {
                if expected.len() == wanted.len() || matches!(probe, Probe::Stopped) {
                    break;
                }
                if let Probe::Window(number) = probe
                    && wanted.contains(number)
                    && !expected.iter().any(|(seen, _)| seen == number)
                {
                    expected.push((*number, id as u64));
                }
            }
            assert_eq!(found, expected, "layout {layout:?} wanted {wanted:?}");
            checked += 1;
        }
    }
    assert_eq!(checked, 625 * 4);
}

#[test]
fn the_scan_stops_once_every_wanted_window_is_found() {
    let mut reads = 0;
    let found = scan(&wanted(&[7]), 100, |id| {
        reads += 1;
        Ok(if id == 5 {
            IdReading::Window(7, id)
        } else {
            IdReading::Absent
        })
    });
    assert_eq!(found, vec![(7, 5)]);
    assert_eq!(reads, 6);
}
