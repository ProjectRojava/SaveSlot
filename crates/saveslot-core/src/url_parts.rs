//! Splits a connection URL (`postgresql://user:pw@host:port/db?sslmode=…`) into the parts a reader
//! cares about, so the form can show the pasted URL coloured by part next to the fields each part
//! filled. Purely textual: the pieces concatenate back to the input exactly, and nothing is
//! decoded or validated here ([`crate::ConnectionProfile::from_url`] does that).

/// What a piece of a connection URL stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UrlPart {
    /// `postgresql`, `postgres`, `cockroachdb`.
    Scheme,
    User,
    Password,
    Host,
    Port,
    Database,
    /// `sslmode`, `sslrootcert`, `sslcert`, `sslkey` parameters.
    Tls,
    /// Any other query parameter, and a fragment.
    Option,
    /// `://`, `:`, `@`, `/`, `?`, `&`, and the key of a `password=` parameter.
    Punctuation,
}

/// One piece of the URL text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlSegment {
    pub part: UrlPart,
    pub text: String,
}

/// The parts of `url`, in order. Every byte of `url` is in exactly one segment, so joining the
/// texts gives `url` back. Text that does not look like a URL becomes a single [`UrlPart::Option`].
pub fn url_segments(url: &str) -> Vec<UrlSegment> {
    let mut out = Segments(Vec::new());
    let Some((scheme, rest)) = url.split_once("://") else {
        out.push(UrlPart::Option, url);
        return out.0;
    };
    out.push(UrlPart::Scheme, scheme);
    out.push(UrlPart::Punctuation, "://");
    // All delimiters are ASCII, so every split below falls on a character boundary.
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, mut rest) = rest.split_at(authority_end);
    // A password may contain `@` only percent-encoded, so the last `@` ends the user info.
    let host_port = match authority.rsplit_once('@') {
        Some((user_info, host_port)) => {
            match user_info.split_once(':') {
                Some((user, password)) => {
                    out.push(UrlPart::User, user);
                    out.push(UrlPart::Punctuation, ":");
                    out.push(UrlPart::Password, password);
                }
                None => out.push(UrlPart::User, user_info),
            }
            out.push(UrlPart::Punctuation, "@");
            host_port
        }
        None => authority,
    };
    // `[::1]:5432` keeps the colons of an IPv6 address in the host.
    let port_at = match host_port.rfind(']') {
        Some(close) => host_port[close..].find(':').map(|i| close + i),
        None => host_port.rfind(':'),
    };
    match port_at {
        Some(i) => {
            out.push(UrlPart::Host, &host_port[..i]);
            out.push(UrlPart::Punctuation, ":");
            out.push(UrlPart::Port, &host_port[i + 1..]);
        }
        None => out.push(UrlPart::Host, host_port),
    }
    if let Some(path) = rest.strip_prefix('/') {
        out.push(UrlPart::Punctuation, "/");
        let end = path.find(['?', '#']).unwrap_or(path.len());
        out.push(UrlPart::Database, &path[..end]);
        rest = &path[end..];
    }
    let (query, fragment) = match rest.find('#') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    if let Some(query) = query.strip_prefix('?') {
        out.push(UrlPart::Punctuation, "?");
        for (n, pair) in query.split('&').enumerate() {
            if n > 0 {
                out.push(UrlPart::Punctuation, "&");
            }
            let key = pair.split_once('=').map_or(pair, |(k, _)| k);
            match key {
                // The key stays plain so the secret is the only text coloured as a password.
                "password" => match pair.split_once('=') {
                    Some((k, v)) => {
                        out.push(UrlPart::Punctuation, &format!("{k}="));
                        out.push(UrlPart::Password, v);
                    }
                    None => out.push(UrlPart::Punctuation, pair),
                },
                "sslmode" | "sslrootcert" | "sslcert" | "sslkey" => out.push(UrlPart::Tls, pair),
                _ => out.push(UrlPart::Option, pair),
            }
        }
    } else {
        out.push(UrlPart::Option, query);
    }
    out.push(UrlPart::Option, fragment);
    out.0
}

struct Segments(Vec<UrlSegment>);

impl Segments {
    /// Append `text`, skipping empty pieces and merging with a previous piece of the same part.
    fn push(&mut self, part: UrlPart, text: &str) {
        if text.is_empty() {
            return;
        }
        match self.0.last_mut() {
            Some(last) if last.part == part => last.text.push_str(text),
            _ => self.0.push(UrlSegment {
                part,
                text: text.to_owned(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use UrlPart::*;

    fn parts(url: &str) -> Vec<(UrlPart, String)> {
        url_segments(url)
            .into_iter()
            .map(|s| (s.part, s.text))
            .collect()
    }

    fn has(url: &str, part: UrlPart, text: &str) -> bool {
        parts(url).contains(&(part, text.to_owned()))
    }

    #[test]
    fn a_full_url_splits_into_its_parts() {
        assert_eq!(
            parts(
                "postgresql://me:s3cret@db.example.com:26257/app?sslmode=verify-full&application_name=x"
            ),
            vec![
                (Scheme, "postgresql".to_owned()),
                (Punctuation, "://".to_owned()),
                (User, "me".to_owned()),
                (Punctuation, ":".to_owned()),
                (Password, "s3cret".to_owned()),
                (Punctuation, "@".to_owned()),
                (Host, "db.example.com".to_owned()),
                (Punctuation, ":".to_owned()),
                (Port, "26257".to_owned()),
                (Punctuation, "/".to_owned()),
                (Database, "app".to_owned()),
                (Punctuation, "?".to_owned()),
                (Tls, "sslmode=verify-full".to_owned()),
                (Punctuation, "&".to_owned()),
                (Option, "application_name=x".to_owned()),
            ]
        );
    }

    #[test]
    fn missing_parts_are_left_out() {
        assert_eq!(
            parts("postgres://localhost"),
            vec![
                (Scheme, "postgres".to_owned()),
                (Punctuation, "://".to_owned()),
                (Host, "localhost".to_owned())
            ]
        );
        assert_eq!(
            parts("postgres://u@h/d"),
            vec![
                (Scheme, "postgres".to_owned()),
                (Punctuation, "://".to_owned()),
                (User, "u".to_owned()),
                (Punctuation, "@".to_owned()),
                (Host, "h".to_owned()),
                (Punctuation, "/".to_owned()),
                (Database, "d".to_owned()),
            ]
        );
    }

    #[test]
    fn an_ipv6_host_keeps_its_colons() {
        assert!(has("postgres://[::1]:5432/db", Host, "[::1]"));
        assert!(has("postgres://[::1]:5432/db", Port, "5432"));
        assert!(has("postgres://[::1]/db", Host, "[::1]"));
    }

    #[test]
    fn a_password_parameter_colours_only_its_value() {
        let url = "postgres://u@h/d?password=pw&sslrootcert=/ca.pem";
        assert!(has(url, Punctuation, "?password="));
        assert!(has(url, Password, "pw"));
        assert!(has(url, Tls, "sslrootcert=/ca.pem"));
    }

    #[test]
    fn text_without_a_scheme_is_one_piece() {
        assert_eq!(
            parts("user:pw@host/db"),
            vec![(Option, "user:pw@host/db".to_owned())]
        );
        assert!(url_segments("").is_empty());
    }

    proptest::proptest! {
        #[test]
        fn the_pieces_always_join_back_to_the_input(s in "\\PC{0,60}") {
            for input in [s.clone(), format!("postgresql://{s}")] {
                let joined: String = url_segments(&input).into_iter().map(|x| x.text).collect();
                proptest::prop_assert_eq!(joined, input);
            }
        }
    }
}
