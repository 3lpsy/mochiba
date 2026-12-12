use super::super::model::{Browser, Result};

pub(super) async fn run(b: &Browser) -> Result {
    // Substitute the OS recognizer while the real dialog owns the draft and microphone lifecycle.
    b.js(r"window.originalSpeech = window.SpeechRecognition;
        window.SpeechRecognition = class {
            start() { window.voiceFixture = this; this.onstart(); }
            stop() {this.onresult({results:[{0:{transcript:'Review the patch.'},isFinal:true}]});this.onend();}
            abort() {window.voiceFixture = null;}
        }").await?;
    b.fill("#composer-message", "Please").await?;
    b.css_click("button[aria-label='Dictate a message']")
        .await?;
    b.click("Start dictation").await?;
    b.js("window.voiceFixture.onresult({results:[{0:{transcript:'Review the'},isFinal:false}]})")
        .await?;
    b.wait_js(
        "return document.querySelector('.voice-status')?.textContent.includes('Review the')",
        "speech preview unavailable",
    )
    .await?;
    b.click("Stop dictation").await?;
    b.wait_js("return document.querySelector('#composer-message').value === 'Please Review the patch.' && !document.querySelector('.voice-dialog')", "dictation did not append to the draft").await?;
    b.css_click("button[aria-label='Dictate a message']")
        .await?;
    b.click("Start dictation").await?;
    b.js("window.voiceFixture.onresult({results:[{0:{transcript:'discard this'},isFinal:false}]})")
        .await?;
    b.click("Cancel").await?;
    b.wait_js("return !window.voiceFixture && document.querySelector('#composer-message').value === 'Please Review the patch.'", "cancelling kept the microphone or changed the draft").await?;
    b.ensure_not_js("return document.querySelector('.transcript')?.textContent.includes('Please Review the patch.')","dictation submitted the draft without Send").await?;
    b.fill("#composer-message", "").await?;
    b.js("window.SpeechRecognition=window.originalSpeech; delete window.voiceFixture; delete window.originalSpeech;").await?;
    Ok(())
}
