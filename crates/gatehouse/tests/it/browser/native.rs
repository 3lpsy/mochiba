use super::model::{Page, Result};
use serde_json::json;
use thirtyfour::Key;

impl Page {
    pub async fn open_composer_controls(&self) -> Result {
        let open = self
            .js("return !!document.querySelector('#composer-controls:popover-open')")
            .await?;
        if !super::model::is_truthy(&open) {
            self.css_click(".composer-controls-trigger").await?;
        }
        Ok(())
    }

    pub async fn native_choose(&self, selector: &str, value: &str) -> Result {
        if super::model::is_truthy(&self.js_args("return !!document.querySelector(arguments[0])?.closest('.launch-context:not([open])')",vec![json!(selector)]).await?) {
            self.css_click(".launch-context > summary").await?;
        }
        self.css_click(&format!("{selector} option[value={}]", json!(value)))
            .await
    }

    pub async fn native_select(&self, selector: &str, value: &str) -> Result {
        self.native_choose(selector, value).await?;
        self.ensure_args(
            "return document.querySelector(arguments[0]).value===arguments[1]",
            vec![json!(selector), json!(value)],
            "native selection was lost",
        )
        .await
    }

    pub async fn terminal_command(&self, selector: &str, text: &str) -> Result {
        self.css_click(selector).await?;
        self.driver
            .action_chain()
            .send_keys(text)
            .send_keys(Key::Enter)
            .perform()
            .await?;
        Ok(())
    }

    pub async fn drag(&self, selector: &str, x: i64, y: i64) -> Result {
        let point=self.js_args("const r=document.querySelector(arguments[0]).getBoundingClientRect();return {x:Math.round(r.x+r.width/2),y:Math.round(r.y+r.height/2)}",vec![json!(selector)]).await?;
        let px = point["x"].as_i64().ok_or("invalid drag x")?;
        let py = point["y"].as_i64().ok_or("invalid drag y")?;
        self.driver
            .action_chain()
            .move_to(px, py)
            .click_and_hold()
            .move_to(x, y)
            .release()
            .perform()
            .await?;
        Ok(())
    }

    pub async fn focus_key(&self, selector: &str, key: Key) -> Result {
        self.js_args(
            "document.querySelector(arguments[0]).focus()",
            vec![json!(selector)],
        )
        .await?;
        self.driver.action_chain().send_keys(key).perform().await?;
        Ok(())
    }
}
