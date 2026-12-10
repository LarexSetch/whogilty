use std::time::Duration;

pub struct Config {
    pub api_url: String,
    pub api_token: String,
    pub timeout: Duration,
}

impl Config {
    /// Reads and checks API_URL, API_TOKEN and REQUEST_TIMEOUT. Returns every problem found.
    pub fn from_env() -> Result<Self, Vec<String>> {
        let get = |name: &str| std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        let mut problems = Vec::new();

        let api_url = get("API_URL");
        match &api_url {
            None => problems.push("API_URL is not set".to_owned()),
            Some(url) if !(url.starts_with("http://") || url.starts_with("https://")) => {
                problems.push(format!("API_URL must start with http:// or https://, got '{url}'"))
            }
            Some(_) => {}
        }
        let api_token = get("API_TOKEN");
        if api_token.is_none() {
            problems.push("API_TOKEN is not set".to_owned());
        }
        let timeout = match get("REQUEST_TIMEOUT") {
            None => {
                problems.push("REQUEST_TIMEOUT is not set".to_owned());
                None
            }
            Some(raw) => match raw.parse::<u64>() {
                Ok(seconds) if seconds > 0 => Some(Duration::from_secs(seconds)),
                _ => {
                    problems.push(format!("REQUEST_TIMEOUT must be a whole number of seconds > 0, got '{raw}'"));
                    None
                }
            },
        };

        match (api_url, api_token, timeout) {
            (Some(api_url), Some(api_token), Some(timeout)) if problems.is_empty() => Ok(Self {
                api_url: api_url.trim_end_matches('/').to_owned(),
                api_token,
                timeout,
            }),
            _ => Err(problems),
        }
    }
}
