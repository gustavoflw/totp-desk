//! Suggests which login a scanned key belongs to. It only suggests: the person decides.
use crate::import::Found;
use crate::totp::parse_key;
use crate::vault::Login;

pub enum Match {
    /// This very key is already on the login at this position.
    Saved(usize),
    /// Logins for the same website, best first. `preselect` is set only when there is no doubt.
    Candidates { likely: Vec<usize>, preselect: Option<usize> },
}

fn plain(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn same_site(issuer: &str, login: &Login) -> bool {
    let issuer = plain(issuer);
    if issuer.len() < 3 {
        return false;
    }
    let name = plain(&login.name);
    let in_name = name.contains(&issuer) || (name.len() >= 3 && issuer.contains(&name));
    // `login.example.co.uk` counts as "example".
    let in_host = login.hosts.iter().any(|host| {
        host.split('.').rev().skip(1).any(|part| part.len() >= 3 && !["com", "www"].contains(&part) && plain(part) == issuer)
    });
    in_name || in_host
}

pub fn find(found: &Found, logins: &[Login]) -> Match {
    let Ok(key) = &found.key else { return Match::Candidates { likely: Vec::new(), preselect: None } };
    let holds_it = |login: &Login| {
        login.totp.as_ref().is_some_and(|raw| parse_key(raw).is_ok_and(|other| other.same_as(key)))
    };
    if let Some(index) = logins.iter().position(holds_it) {
        return Match::Saved(index);
    }

    let account = found.account.trim();
    let mut scored: Vec<(u8, usize)> = logins
        .iter()
        .enumerate()
        .filter_map(|(index, login)| {
            // The website has to match. An email address is used on too many sites to mean anything alone.
            let user = !account.is_empty() && login.username.trim().eq_ignore_ascii_case(account);
            same_site(&found.issuer, login).then_some((u8::from(user), index))
        })
        .collect();
    scored.sort_by_key(|&(score, index)| (std::cmp::Reverse(score), index));

    let mut full = scored.iter().filter(|(score, _)| *score == 1);
    let preselect = match (full.next(), full.next()) {
        (Some(&(_, index)), None) if logins[index].totp.is_none() => Some(index),
        _ => None,
    };
    Match::Candidates { likely: scored.into_iter().map(|(_, index)| index).collect(), preselect }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::Collection;

    fn login(name: &str, username: &str, host: &str, totp: Option<&str>) -> Login {
        Login {
            id: name.into(),
            name: name.into(),
            username: username.into(),
            hosts: vec![host.into()],
            totp: totp.map(|t| zeroize::Zeroizing::new(t.into())),
            revision: String::new(),
        }
    }

    fn scanned() -> Collection {
        let mut all = Collection::default();
        all.add("otpauth://totp/Acme:me@x.com?secret=JBSWY3DPEHPK3PXP&issuer=Acme").unwrap();
        all
    }

    fn candidates(logins: &[Login]) -> (Vec<usize>, Option<usize>) {
        match find(&scanned().keys[0], logins) {
            Match::Candidates { likely, preselect } => (likely, preselect),
            Match::Saved(_) => panic!("not saved yet"),
        }
    }

    #[test]
    fn preselects_only_a_single_clear_match() {
        let one = [login("Other", "me@x.com", "other.com", None), login("Work", "ME@x.com", "sso.acme.co.uk", None)];
        assert_eq!(candidates(&one), (vec![1], Some(1)));

        let same_email_only = [login("Other", "me@x.com", "other.com", None)];
        assert_eq!(candidates(&same_email_only), (vec![], None));

        let two = [login("Acme", "me@x.com", "acme.com", None), login("Acme 2", "me@x.com", "acme.com", None)];
        assert_eq!(candidates(&two).1, None);

        let other_account = [login("Acme", "boss@x.com", "acme.com", None)];
        assert_eq!(candidates(&other_account), (vec![0], None));

        let has_key = [login("Acme", "me@x.com", "acme.com", Some("GEZDGNBVGY3TQOJQ"))];
        assert_eq!(candidates(&has_key), (vec![0], None));
    }

    #[test]
    fn notices_a_key_that_is_already_saved() {
        let logins = [login("Anything", "", "a.com", Some("jbsw y3dp ehpk 3pxp"))];
        assert!(matches!(find(&scanned().keys[0], &logins), Match::Saved(0)));
    }
}
