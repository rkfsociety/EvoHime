//! Provider-reported tokens and conservative USD estimates.
//! DeepSeek official pricing checked 2026-12-15:
//! https://api-docs.deepseek.com/quick_start/pricing/
//! Integer nanodollars per token avoid rounding tiny charges to zero.
use serde_json::{json,Value};

#[derive(Default)]
pub(super) struct Totals{
    requests:u64,missing:u64,input:u64,output:u64,cached:u64,
    unknown_price:u64,priced:u64,cache_unknown:u64,min_nanos:u64,max_nanos:u64,
}
impl Totals{
    pub(super) fn from_value(v:&Value)->Self{
        let n=|key:&str|v[key].as_u64().unwrap_or(0);
        Self{requests:n("requests"),missing:n("missing"),input:n("input"),output:n("output"),cached:n("cached"),
            unknown_price:n("unknown_price"),priced:n("priced"),cache_unknown:n("cache_unknown"),min_nanos:n("min_nanos"),max_nanos:n("max_nanos")}
    }
    pub(super) fn value(&self)->Value{
        json!({"requests":self.requests,"missing":self.missing,"input":self.input,"output":self.output,"cached":self.cached,
            "unknown_price":self.unknown_price,"priced":self.priced,"cache_unknown":self.cache_unknown,"min_nanos":self.min_nanos,"max_nanos":self.max_nanos})
    }
    pub(super) fn start(&mut self){self.requests=self.requests.saturating_add(1);self.missing=self.missing.saturating_add(1);}
    pub(super) fn response(&mut self,provider:&str,model:&str,usage:&Value){
        let (Some(input),Some(output))=(usage["prompt_tokens"].as_u64(),usage["completion_tokens"].as_u64())else{return;};
        self.missing=self.missing.saturating_sub(1);
        self.input=self.input.saturating_add(input);self.output=self.output.saturating_add(output);
        let cached=usage["cache_read_input_tokens"].as_u64().filter(|n|*n<=input);
        if let Some(hit)=cached{self.cached=self.cached.saturating_add(hit);}else{self.cache_unknown=self.cache_unknown.saturating_add(1);}
        let Some((hit,miss,out))=rates(provider,model) else {self.unknown_price=self.unknown_price.saturating_add(1);return;};
        self.priced=self.priced.saturating_add(1);
        // Off-peak and peak form a range rather than assuming a holiday calendar,
        // billing timestamp, or cache hit when the provider did not report it.
        let min=cost(input,output,cached.unwrap_or(input),hit,miss,out);
        let max=cost(input,output,cached.unwrap_or(0),hit,miss,out).saturating_mul(2);
        self.min_nanos=self.min_nanos.saturating_add(min);self.max_nanos=self.max_nanos.saturating_add(max);
    }
}
fn cost(input:u64,output:u64,cached:u64,hit:u64,miss:u64,out:u64)->u64{
    cached.saturating_mul(hit).saturating_add(input.saturating_sub(cached).saturating_mul(miss)).saturating_add(output.saturating_mul(out))
}
fn rates(provider:&str,model:&str)->Option<(u64,u64,u64)>{
    if provider!="deepseek"{return None;}
    match model{
        "deepseek-flash"|"deepseek-v4-flash"|"deepseek-v4-flash-vision-exp"=>Some((3,150,600)),
        "deepseek-v4-pro"=>Some((22,660,1980)),
        _=>None,
    }
}
pub(super) fn summary(v:&Value)->String{
    let t=Totals::from_value(v);
    if t.requests==0{return String::new();}
    let price=if t.priced>0{format!("Оценка: ${:.9}–${:.9}",t.min_nanos as f64/1e9,t.max_nanos as f64/1e9)}else{"Стоимость неизвестна".to_owned()};
    let partial=if t.missing>0||t.unknown_price>0{" (неполные данные)"}else{""};
    format!("Запросов: {}; вход: {}; выход: {}; из кеша: {}; {}{}",t.requests,t.input,t.output,t.cached,price,partial)
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn flash_and_pro_use_official_cache_rates(){
        let mut t=Totals::default();t.start();
        t.response("deepseek","deepseek-flash",&json!({"prompt_tokens":1000,"completion_tokens":200,"cache_read_input_tokens":800}));
        assert_eq!(t.min_nanos,152400);assert_eq!(t.max_nanos,304800);
        t.start();t.response("deepseek","deepseek-v4-pro",&json!({"prompt_tokens":1000,"completion_tokens":200,"cache_read_input_tokens":800}));
        assert_eq!(t.min_nanos,698000);assert_eq!(t.max_nanos,1396000);
        assert_eq!(t.input,2000);assert_eq!(t.output,400);assert_eq!(t.cached,1600);
    }
    #[test]fn unknown_rates_or_missing_usage_are_not_zero_cost(){
        let mut t=Totals::default();t.start();t.response("unorouter","deepseek-flash:free",&json!({"prompt_tokens":100,"completion_tokens":10}));t.start();
        assert_eq!(t.unknown_price,1);assert_eq!(t.missing,1);assert_eq!(t.priced,0);
        assert!(summary(&t.value()).contains("Стоимость неизвестна"));
    }
    #[test]fn missing_cache_is_bounded_and_totals_round_trip(){
        let mut t=Totals::default();t.start();t.response("deepseek","deepseek-flash",&json!({"prompt_tokens":1000,"completion_tokens":0}));
        assert_eq!(t.min_nanos,3000);assert_eq!(t.max_nanos,300000);
        assert_eq!(Totals::from_value(&t.value()).value(),t.value());
    }
}
