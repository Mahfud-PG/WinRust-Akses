//! Switching Windows radios (Windows.Devices.Radios), shared by the Quick Settings tiles and WinRust Settings.
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioState};

/// Asks every radio to switch to `state`. Some(true): all of them allowed it; Some(false): at least one refused or failed;
/// None: there was no radio to ask. Every radio is asked even after a refusal, so airplane mode does not half-apply.
///
/// `SetStateAsync` answers Ok(DeniedByUser) and leaves the radio alone when Windows' "let apps control device radios" privacy
/// setting is off, so the status has to be read: a plain `is_ok()` would call that a switch (#933).
pub fn switch<'a>(radios: impl IntoIterator<Item = &'a Radio>, state: RadioState) -> Option<bool> {
    all_allowed(radios.into_iter().map(|r| r.SetStateAsync(state).and_then(|a| a.join())))
}

fn all_allowed(results: impl IntoIterator<Item = windows::core::Result<RadioAccessStatus>>) -> Option<bool> {
    results.into_iter().fold(None, |all, r| Some(all.unwrap_or(true) & r.is_ok_and(|s| s == RadioAccessStatus::Allowed)))
}

#[cfg(test)]
mod tests {
    use super::{RadioAccessStatus, all_allowed};

    #[test]
    fn a_refused_radio_is_not_a_switch() {
        let ok = || Ok(RadioAccessStatus::Allowed);
        assert_eq!(all_allowed([]), None);
        assert_eq!(all_allowed([ok()]), Some(true));
        assert_eq!(all_allowed([ok(), ok()]), Some(true));
        // "let apps control device radios" off: the call succeeds, the radio does not move
        assert_eq!(all_allowed([Ok(RadioAccessStatus::DeniedByUser)]), Some(false));
        assert_eq!(all_allowed([Ok(RadioAccessStatus::DeniedBySystem)]), Some(false));
        assert_eq!(all_allowed([Ok(RadioAccessStatus::Unspecified)]), Some(false));
        assert_eq!(all_allowed([ok(), Ok(RadioAccessStatus::DeniedByUser)]), Some(false));
        assert_eq!(all_allowed([Err(windows::core::Error::empty())]), Some(false));
        // every radio is still asked, so one refusal does not stop the rest
        let mut asked = 0;
        assert_eq!(all_allowed([Ok(RadioAccessStatus::DeniedByUser), ok()].into_iter().inspect(|_| asked += 1)), Some(false));
        assert_eq!(asked, 2);
    }
}
