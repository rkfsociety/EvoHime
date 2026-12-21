//! Per-turn cancellation and export-only, allowlisted measurements.
use serde_json::{json,Value};
use std::sync::Mutex;
use tokio::sync::oneshot;

struct Active { chat:String, turn:String, signal:Option<oneshot::Sender<()>> }
static ACTIVE:Mutex<Option<Active>>=Mutex::new(None);

pub(super) fn is_active(chat: &str, turn: &str) -> bool {
    ACTIVE.lock().is_ok_and(|slot| {
        slot.as_ref().is_some_and(|active| active.chat == chat && active.turn == turn)
    })
}

// CHAT_LOCK serializes registrations. The UI never waits on CHAT_LOCK.
pub(super) struct Registration;
impl Drop for Registration {
    fn drop(&mut self){if let Ok(mut slot)=ACTIVE.lock(){slot.take();}}
}
pub(super) fn register(chat:&str,turn:&str)->Result<(Registration,oneshot::Receiver<()>),String>{
    let (signal,rx)=oneshot::channel();
    let mut slot=ACTIVE.lock().map_err(|_|"Cancellation unavailable")?;
    *slot=Some(Active{chat:chat.into(),turn:turn.into(),signal:Some(signal)});
    Ok((Registration,rx))
}
fn stop(slot:&mut Option<Active>,chat:&str,turn:&str)->bool{
    if !slot.as_ref().is_some_and(|a|a.chat==chat&&a.turn==turn){return false;}
    slot.as_mut().and_then(|a|a.signal.take()).is_some_and(|signal|signal.send(()).is_ok())
}
#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_stopTurn(
    mut env:jni::JNIEnv,_class:jni::objects::JClass,chat:jni::objects::JString,turn:jni::objects::JString,
)->jni::sys::jboolean{
    let Ok(chat)=env.get_string(&chat).map(String::from) else{return 0;};
    let Ok(turn)=env.get_string(&turn).map(String::from) else{return 0;};
    ACTIVE.lock().is_ok_and(|mut slot|stop(&mut slot,&chat,&turn)) as u8
}

pub(super) fn result_metrics(raw:&str)->Value{
    let mut metrics=json!({"bytes":raw.len()});
    if raw.len()>131072{return metrics;}
    if let Ok(v)=serde_json::from_str::<Value>(raw){
        let output=&v["output"];
        for key in ["offset","end_offset","start_line","total_chars","next_offset","total"]{
            if let Some(n)=output[key].as_u64(){metrics[key]=json!(n);}
        }
        if let Some(sha)=output["base_sha"].as_str().filter(|s|s.len()==40&&s.bytes().all(|b|b.is_ascii_hexdigit())){
            metrics["base_sha"]=json!(sha);
        }
    }
    metrics
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn stop_is_scoped_and_consumed_once(){
        let (signal,mut rx)=oneshot::channel();
        let mut slot=Some(Active{chat:"a".into(),turn:"1".into(),signal:Some(signal)});
        assert!(!stop(&mut slot,"b","1"));
        assert!(!stop(&mut slot,"a","2"));
        assert!(stop(&mut slot,"a","1"));
        assert!(!stop(&mut slot,"a","1"));
        assert!(rx.try_recv().is_ok());
    }
    #[test]
    fn no_source_or_untrusted_strings(){
        let m=result_metrics(r#"{"output":{"offset":3,"end_offset":7,"text":"secret","base_sha":"secret","total":"secret"}}"#);
        assert_eq!(m["offset"],3);
        assert_eq!(m["end_offset"],7);
        assert!(!m.to_string().contains("secret"));
    }
}
