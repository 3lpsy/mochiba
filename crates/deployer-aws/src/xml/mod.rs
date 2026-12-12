mod ec2;
mod parser;

pub(crate) use ec2::{
    Ec2Instance, parse_describe_instances, parse_error_code, parse_run_instances,
    parse_terminate_instances,
};
#[cfg(test)]
pub(crate) use parser::XmlError;
