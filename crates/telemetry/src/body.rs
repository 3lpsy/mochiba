use std::{
    pin::Pin,
    task::{Context as TaskContext, Poll},
};

use axum::body::{Body, Bytes};
use http_body::{Body as HttpBody, Frame, SizeHint};
use opentelemetry::{
    Context, KeyValue,
    trace::{Status, TraceContextExt},
};

pub(crate) struct TracedBody {
    inner: Body,
    context: Context,
    finished: bool,
}

impl TracedBody {
    pub fn wrap(inner: Body, context: Context) -> Body {
        if inner.is_end_stream() {
            context.span().end();
            return inner;
        }
        Body::new(Self {
            inner,
            context,
            finished: false,
        })
    }

    fn finish(&mut self, error: Option<&'static str>) {
        if self.finished {
            return;
        }
        self.finished = true;
        let span = self.context.span();
        if let Some(error) = error {
            span.set_attribute(KeyValue::new("error.type", error));
            span.set_status(Status::error(error));
        }
        span.end();
    }
}

impl HttpBody for TracedBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let context = self.context.clone();
        let _guard = context.attach();
        let frame = Pin::new(&mut self.inner).poll_frame(cx);
        match &frame {
            Poll::Ready(None) => self.finish(None),
            Poll::Ready(Some(Err(_))) => self.finish(Some("http.body_error")),
            Poll::Ready(Some(Ok(_))) if self.inner.is_end_stream() => self.finish(None),
            _ => {}
        }
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }
    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for TracedBody {
    fn drop(&mut self) {
        self.finish(Some("http.cancelled"));
    }
}
