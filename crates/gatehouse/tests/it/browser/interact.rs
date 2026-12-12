use super::model::{Page, Result, is_truthy};
use serde_json::{Value, json};
use std::time::Duration;
use thirtyfour::By;

impl Page {
    pub async fn js(&self, script: &str) -> Result<Value> {
        self.js_args(script, Vec::new()).await
    }
    pub async fn js_args(&self, script: &str, args: Vec<Value>) -> Result<Value> {
        Ok(self.driver.execute(script, args).await?.json().clone())
    }
    pub async fn async_js(&self, script: &str) -> Result<Value> {
        Ok(self
            .driver
            .execute_async(script, Vec::new())
            .await?
            .json()
            .clone())
    }
    pub async fn wait_js(&self, script: &str, description: &str) -> Result<Value> {
        self.wait_args(script, Vec::new(), description).await
    }
    pub async fn wait_args(
        &self,
        script: &str,
        args: Vec<Value>,
        description: &str,
    ) -> Result<Value> {
        self.wait_timed(script, args, description, Duration::from_secs(30))
            .await
    }
    pub async fn wait_long(&self, script: &str, description: &str) -> Result<Value> {
        self.wait_timed(script, Vec::new(), description, Duration::from_secs(60))
            .await
    }
    async fn wait_timed(
        &self,
        script: &str,
        args: Vec<Value>,
        description: &str,
        timeout: Duration,
    ) -> Result<Value> {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut last = String::new();
        loop {
            match self.js_args(script, args.clone()).await {
                Ok(value) if is_truthy(&value) => return Ok(value),
                Ok(_) => {}
                Err(error) => last = error.to_string(),
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!("{description}; {last}").into());
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }
    pub async fn ensure_js(&self, script: &str, description: &str) -> Result {
        let value = self.js(script).await?;
        if !is_truthy(&value) {
            return Err(format!("{description}: {value}").into());
        }
        Ok(())
    }
    pub async fn ensure_args(&self, script: &str, args: Vec<Value>, description: &str) -> Result {
        let value = self.js_args(script, args).await?;
        if !is_truthy(&value) {
            return Err(format!("{description}: {value}").into());
        }
        Ok(())
    }
    pub async fn click(&self, text: &str) -> Result {
        self.wait_args("const b=[...document.querySelectorAll('button,.settings-tabs a')].find(b=>(b.textContent.trim()===arguments[0]||b.getAttribute('aria-label')===arguments[0])&&b.getClientRects().length&&!b.disabled);if(!b)return false;b.click();return true;",vec![json!(text)],&format!("button unavailable: {text}")).await?;
        Ok(())
    }
    pub async fn text_js(&self, script: &str) -> Result<String> {
        self.js(script)
            .await?
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "browser result was not a string".into())
    }
    pub async fn ensure_not_js(&self, script: &str, description: &str) -> Result {
        if is_truthy(&self.js(script).await?) {
            return Err(description.to_owned().into());
        }
        Ok(())
    }
    pub async fn data_request(&self, method: &str, path: &str, body: Value) -> Result<Value> {
        let result = self.driver.execute_async("const [method,path,body,done]=arguments;fetch('/api/v1/browser/me').then(r=>r.json()).then(auth=>fetch(path,{method,headers:{'Content-Type':'application/json','X-CSRF-Token':auth.csrf_token},...(body===null?{}:{body:JSON.stringify(body)})})).then(async r=>done({status:r.status,body:await r.json()})).catch(e=>done({error:String(e)}))",vec![json!(method),json!(path),body]).await?.json().clone();
        if !matches!(result["status"].as_u64(), Some(200 | 201)) {
            return Err(format!("fixture request failed {method} {path}: {result}").into());
        }
        Ok(result["body"].clone())
    }
    pub async fn patched<F>(&self, install: &str, restore: &str, action: F) -> Result
    where
        F: AsyncFnOnce() -> Result,
    {
        self.js(install).await?;
        let result = action().await;
        let restored = self.js(restore).await;
        match (result, restored) {
            (Err(primary), Err(cleanup)) => {
                Err(format!("{primary}; browser patch cleanup: {cleanup}").into())
            }
            (Err(primary), _) => Err(primary),
            (Ok(()), Err(cleanup)) => Err(cleanup),
            (Ok(()), Ok(_)) => Ok(()),
        }
    }
    pub async fn native_click(&self, text: &str) -> Result {
        self.driver.execute("return [...document.querySelectorAll('button,.settings-tabs a')].find(b=>(b.textContent.trim()===arguments[0]||b.getAttribute('aria-label')===arguments[0])&&b.getClientRects().length)",vec![json!(text)]).await?.element()?.click().await?;
        Ok(())
    }
    pub async fn fill(&self, selector: &str, value: &str) -> Result {
        self.js_args("const e=document.querySelector(arguments[0]);e.value=arguments[1];e.dispatchEvent(new Event('input',{bubbles:true}));",vec![json!(selector),json!(value)]).await?;
        Ok(())
    }
    pub async fn select(&self, selector: &str, value: &str) -> Result {
        self.wait_args("return [...(document.querySelector(arguments[0])?.options??[])].some(o=>o.value===arguments[1]&&!o.disabled)",vec![json!(selector),json!(value)],"select option unavailable").await?;
        self.js_args("const e=document.querySelector(arguments[0]);e.value=arguments[1];e.dispatchEvent(new Event('change',{bubbles:true}));",vec![json!(selector),json!(value)]).await?;
        Ok(())
    }
    pub async fn css_click(&self, selector: &str) -> Result {
        self.driver.find(By::Css(selector)).await?.click().await?;
        Ok(())
    }
    pub async fn viewport(&self, width: u32) -> Result {
        self.viewport_size(width, 900).await
    }
    pub async fn viewport_size(&self, width: u32, height: u32) -> Result {
        self.driver
            .cdp()
            .send_raw(
                "Emulation.setDeviceMetricsOverride",
                json!({"width":width,"height":height,"deviceScaleFactor":1,"mobile":false}),
            )
            .await?;
        Ok(())
    }
    /// A phone width, settled. The app closes the session drawer when the width becomes a phone's,
    /// and a toggle sent around that moment can reopen the drawer over the page, so wait for the app.
    pub async fn phone_viewport(&self, width: u32) -> Result {
        self.viewport(width).await?;
        self.wait_js(
            "return !document.querySelector('.session-sidebar')",
            "phone width did not close the session drawer",
        )
        .await?;
        Ok(())
    }
    pub async fn screenshot(&self, name: &str) -> Result {
        self.driver.screenshot(&self.output.join(name)).await?;
        Ok(())
    }
    pub async fn keys(&self, text: &str) -> Result {
        self.driver.action_chain().send_keys(text).perform().await?;
        Ok(())
    }
}
