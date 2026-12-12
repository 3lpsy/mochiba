use tonic::Request;
use tonic_prost::ProstCodec;

use super::client::{client, status_error};
use super::{Enrollment, GrpcConnector, messages};
use crate::ControlError;

impl GrpcConnector {
    pub async fn renew(&self, certificate_request_pem: &str) -> Result<Enrollment, ControlError> {
        if certificate_request_pem.is_empty() || certificate_request_pem.len() > 16_384 {
            return Err(ControlError::Invalid);
        }
        let endpoint = self
            .tls
            .endpoint()?
            .timeout(std::time::Duration::from_secs(30));
        let channel = endpoint
            .connect()
            .await
            .map_err(|_| ControlError::Unavailable)?;
        let mut client = client(channel);
        client
            .ready()
            .await
            .map_err(|_| ControlError::Unavailable)?;
        let response: tonic::Response<messages::EnrollmentResponse> =
            gatehouse_trace_context::operation_result(
                gatehouse_trace_context::Operation::GatewayCall,
                client.unary(
                    Request::new(messages::RenewalRequest {
                        certificate_request_pem: certificate_request_pem.as_bytes().to_vec(),
                    }),
                    "/gatehouse.orchestrator.v1.OrchestratorGateway/Renew"
                        .parse()
                        .map_err(|_| ControlError::Invalid)?,
                    ProstCodec::default(),
                ),
            )
            .await
            .map_err(|status| status_error(&status))?;
        let response = response.into_inner();
        if response.state != "approved"
            || response.enrollment_id.is_empty()
            || response.enrollment_id.len() > 128
            || response.certificate_pem.is_empty()
            || response.certificate_pem.len() > 65_536
            || response.ca_certificate_pem.is_empty()
            || response.ca_certificate_pem.len() > 65_536
        {
            return Err(ControlError::Invalid);
        }
        Ok(Enrollment {
            enrollment_id: response.enrollment_id,
            is_approved: true,
            certificate_pem: response.certificate_pem,
            ca_certificate_pem: response.ca_certificate_pem,
        })
    }
}
