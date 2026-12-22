use super::sdk_connection::intentional_session_close_result;
use agent_client_protocol::Error;

#[test]
fn session_close_real_failure_stays_an_error() {
    let mut error = Error::internal_error();
    error.message = "close failed".to_string();
    let result = intentional_session_close_result::<()>(Err(error));
    assert!(matches!(result, Err(message) if message.contains("ACP session/close failed")));
}
