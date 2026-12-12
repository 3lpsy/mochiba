# Authorization guards

Enrollment, session services and the gRPC gateway share `MachineAccess` checks
for worker leases and active machine connections. Each check reads the current
lease or profile so a revoked grant takes effect during an open connection.
