// SPDX-License-Identifier: Apache-2.0

//! Calls to the services of the TV, through its command line tool.

use std::time::Duration;

use russh::{client::Msg, Channel, ChannelMsg};
use serde_json::Value;
use tokio::time::timeout;

use crate::{
    ssh::{Session, MAX_OUTPUT},
    TvError,
};

/// Calls a method that answers once.
pub async fn call(
    session: &Session,
    uri: &str,
    parameters: &Value,
    limit: Duration,
) -> Result<Value, TvError> {
    request(session, "-n 1", uri, parameters, limit, |reply| {
        Some(Ok(reply.clone()))
    })
    .await
}

/// Calls a method that answers several times, until `finished` returns a result.
pub async fn subscribe<T>(
    session: &Session,
    uri: &str,
    parameters: &Value,
    limit: Duration,
    finished: impl FnMut(&Value) -> Option<Result<T, TvError>>,
) -> Result<T, TvError> {
    request(session, "-i", uri, parameters, limit, finished).await
}

async fn request<T>(
    session: &Session,
    options: &str,
    uri: &str,
    parameters: &Value,
    limit: Duration,
    finished: impl FnMut(&Value) -> Option<Result<T, TvError>>,
) -> Result<T, TvError> {
    let no_answer = |why: &str| TvError::Connection(format!("no answer to {uri}: {why}"));
    let command = command(options, uri, parameters);
    let mut channel = timeout(limit, session.start(&command))
        .await
        .map_err(|_| no_answer("the command did not start"))??;

    let result = match timeout(limit, read(&mut channel, finished)).await {
        Ok(Ok(result)) => result,
        Ok(Err(why)) => Err(no_answer(&why)),
        Err(_) => Err(no_answer(&format!(
            "{} seconds have passed",
            limit.as_secs()
        ))),
    };
    // Only now: the tool prints nothing if its input ends before the answer is there, and with the input open it never ends,
    // not even after a single answer. If this fails, the connection is gone and the tool with it.
    let _ = channel.eof().await;
    let _ = channel.close().await;
    result
}

/// Reads replies until one of them is the last. The outer error is what the tool said instead of replying.
async fn read<T>(
    channel: &mut Channel<Msg>,
    mut finished: impl FnMut(&Value) -> Option<Result<T, TvError>>,
) -> Result<Result<T, TvError>, String> {
    let (mut buffer, mut errors, mut total) = (Vec::new(), Vec::new(), 0);
    while let Some(message) = channel.wait().await {
        let (data, is_error) = match message {
            ChannelMsg::Data { data } => (data, false),
            ChannelMsg::ExtendedData { data, .. } => (data, true),
            _ => continue,
        };
        total += data.len();
        if total > MAX_OUTPUT {
            return Err("the TV sends too much".to_owned());
        }
        if is_error {
            errors.extend_from_slice(&data);
            continue;
        }
        buffer.extend_from_slice(&data);
        let Ok((replies, used)) = complete_replies(&buffer) else {
            return Err(format!(
                "{:?} is not JSON",
                String::from_utf8_lossy(&buffer)
            ));
        };
        buffer.drain(..used);
        for reply in replies {
            match check(reply).map(|reply| finished(&reply)) {
                Ok(None) => {}
                Ok(Some(result)) => return Ok(result),
                Err(refusal) => return Ok(Err(refusal)),
            }
        }
    }
    Err(format!(
        "the command has ended. {}",
        String::from_utf8_lossy(&errors).trim()
    ))
}

/// The TV hands the command to a shell, so both arguments need quotes that nothing can get out of.
fn command(options: &str, uri: &str, parameters: &Value) -> String {
    format!(
        "/usr/bin/luna-send-pub {options} {} {}",
        quote(uri),
        quote(&parameters.to_string())
    )
}

/// Between single quotes the shell takes everything literally, except for a single quote.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Returns the replies that have arrived completely, and how many bytes they take.
fn complete_replies(buffer: &[u8]) -> serde_json::Result<(Vec<Value>, usize)> {
    let mut stream = serde_json::Deserializer::from_slice(buffer).into_iter();
    let (mut replies, mut used) = (Vec::new(), 0);
    loop {
        match stream.next() {
            Some(Ok(reply)) => {
                replies.push(reply);
                used = stream.byte_offset();
            }
            Some(Err(e)) if !e.is_eof() => return Err(e),
            _ => return Ok((replies, used)),
        }
    }
}

/// Every service of the TV reports errors in the same fields.
fn check(reply: Value) -> Result<Value, TvError> {
    if reply["returnValue"] == false {
        let text = reply["errorText"].as_str().unwrap_or("without a reason");
        return Err(TvError::Rejected(match &reply["errorCode"] {
            Value::Null => text.to_owned(),
            code => format!("{text} ({code})"),
        }));
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn nothing_gets_out_of_the_quotes() {
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("'; rm -rf / #$(x)`x`"), r"''\''; rm -rf / #$(x)`x`'");
        assert_eq!(
            command("-n 1", "luna://a/b", &json!({ "id": "it's" })),
            r#"/usr/bin/luna-send-pub -n 1 'luna://a/b' '{"id":"it'\''s"}'"#
        );
    }

    #[test]
    fn replies_are_found_wherever_the_network_cuts_them() {
        let text = "{\"a\":1}\n{\"b\":\n \"}{\"}\n";
        for cut in 0..text.len() {
            let mut buffer = text.as_bytes()[..cut].to_vec();
            let (mut replies, used) = complete_replies(&buffer).unwrap();
            buffer.drain(..used);
            buffer.extend_from_slice(&text.as_bytes()[cut..]);
            replies.extend(complete_replies(&buffer).unwrap().0);
            assert_eq!(
                replies,
                [json!({ "a": 1 }), json!({ "b": "}{" })],
                "cut at {cut}"
            );
        }
        assert!(complete_replies(b"sh: not found").is_err());
    }

    #[test]
    fn errors_of_the_tv_are_passed_on() {
        let error =
            check(json!({ "returnValue": false, "errorCode": -1, "errorText": "Unknown method" }))
                .unwrap_err();
        assert!(matches!(error, TvError::Rejected(text) if text == "Unknown method (-1)"));
        assert!(check(json!({ "returnValue": true })).is_ok());
        assert!(check(json!({ "details": {} })).is_ok());
    }
}
