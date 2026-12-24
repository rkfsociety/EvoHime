//! Per-turn cancellation and export-only, allowlisted measurements.
use serde_json::{json,Value};
use std::sync::Mutex;
use tokio::sync::oneshot;

struct Active { chat:String, turn:String, signal:Option<oneshot::Sender<()>> }
static ACTIVE:Mutex<Vec<Active>>=Mutex::new(Vec::new());

pub(super) fn is_active(chat: &str, turn: &str) -> bool {
    ACTIVE.lock().is_ok_and(|slots|slots.iter().any(|a|a.chat==chat&&a.turn==turn))
}

// One registration per conversation; dropping it never clears another chat.
pub(super) struct Registration{chat:String,turn:String}
impl Drop for Registration {
    fn drop(&mut self){
        if let Ok(mut slots)=ACTIVE.lock(){slots.retain(|a|a.chat!=self.chat||a.turn!=self.turn);}
    }
}
pub(super) fn register(chat:&str,turn:&str)->Result<(Registration,oneshot::Receiver<()>),String>{
    let (signal,rx)=oneshot::channel();
    let mut slots=ACTIVE.lock().map_err(|_|"Cancellation unavailable")?;
    if slots.iter().any(|a|a.chat==chat){return Err("Chat already running".into());}
    slots.push(Active{chat:chat.into(),turn:turn.into(),signal:Some(signal)});
    Ok((Registration{chat:chat.into(),turn:turn.into()},rx))
}
fn stop(slots:&mut [Active],chat:&str,turn:&str)->bool{
    slots.iter_mut().find(|a|a.chat==chat&&a.turn==turn)
        .and_then(|a|a.signal.take()).is_some_and(|signal|signal.send(()).is_ok())
}
#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_stopTurn(
    mut env:jni::JNIEnv,_class:jni::objects::JClass,chat:jni::objects::JString,turn:jni::objects::JString,
)->jni::sys::jboolean{
    let Ok(chat)=env.get_string(&chat).map(String::from) else{return 0;};
    let Ok(turn)=env.get_string(&turn).map(String::from) else{return 0;};
    ACTIVE.lock().is_ok_and(|mut slots|stop(&mut slots,&chat,&turn)) as u8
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
        let (other_signal,mut other_rx)=oneshot::channel();
        let mut slots=vec![Active{chat:"a".into(),turn:"1".into(),signal:Some(signal)},
            Active{chat:"b".into(),turn:"2".into(),signal:Some(other_signal)}];
        assert!(!stop(&mut slots,"b","1"));
        assert!(!stop(&mut slots,"a","2"));
        assert!(stop(&mut slots,"a","1"));
        assert!(!stop(&mut slots,"a","1"));
        assert!(rx.try_recv().is_ok());
        assert!(other_rx.try_recv().is_err());
        assert!(stop(&mut slots,"b","2"));
        assert!(other_rx.try_recv().is_ok());
    }
    #[test]
    fn dropping_registration_preserves_other_turn(){
        let (first,_)=register("parallel-test-a","1").unwrap();
        let (second,_)=register("parallel-test-b","2").unwrap();
        assert!(register("parallel-test-a","3").is_err());
        drop(first);
        assert!(!is_active("parallel-test-a","1"));
        assert!(is_active("parallel-test-b","2"));
        drop(second);
        assert!(!is_active("parallel-test-b","2"));
    }
    #[test]
    fn no_source_or_untrusted_strings(){
        let m=result_metrics(r#"{"output":{"offset":3,"end_offset":7,"text":"secret","base_sha":"secret","total":"secret"}}"#);
        assert_eq!(m["offset"],3);
        assert_eq!(m["end_offset"],7);
        assert!(!m.to_string().contains("secret"));
    }
}
