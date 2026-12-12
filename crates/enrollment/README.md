# Machine enrollment

The management API and gRPC gateway use `EnrollmentService` to mint enrollment
tokens, approve certificate requests and revoke machines. Worker provisioning
can prepare an enrollment to persist in the same transaction as its lease.

An enrollment binds one certificate request to a profile and machine. Retrying
an approved enrollment with that request returns the stored certificate.
