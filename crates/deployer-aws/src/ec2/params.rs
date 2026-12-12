use base64::{Engine, engine::general_purpose::STANDARD};
use deployer::{Bootstrap, DeployError};
use uuid::Uuid;

use crate::{config::AwsEc2DeployConfig, sigv4::percent_encode_rfc3986};

pub(crate) const EC2_API_VERSION: &str = "2016-11-15";
pub(crate) const TAG_LEASE_KEY: &str = "mochiba:lease";
pub(crate) const TAG_MANAGED_BY_KEY: &str = "mochiba:managed-by";
pub(crate) const TAG_MANAGED_BY_VALUE: &str = "gatehouse";
pub(crate) const TAG_OWNER_KEY: &str = "mochiba:owner";
pub(crate) const MAX_USER_DATA_BYTES: usize = 16_384;

/// Encodes EC2 Query API parameters as an RFC 3986 form-urlencoded body.
pub(crate) fn encode_form_body(params: &[(String, String)]) -> String {
    params
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                percent_encode_rfc3986(k),
                percent_encode_rfc3986(v)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// Builds EC2 `RunInstances` parameters with `IMDSv2`, encrypted `gp3`, and atomic ownership tags.
pub(crate) fn run_instances_params(
    config: &AwsEc2DeployConfig,
    id: Uuid,
    cloud_config: &str,
) -> Result<Vec<(String, String)>, DeployError> {
    if cloud_config.is_empty() || cloud_config.len() > MAX_USER_DATA_BYTES {
        return Err(DeployError::Invalid);
    }
    let user_data = STANDARD.encode(cloud_config.as_bytes());
    let lease_str = id.to_string();

    let mut params = vec![
        pair("Action", "RunInstances"),
        pair("Version", EC2_API_VERSION),
        pair("MinCount", "1"),
        pair("MaxCount", "1"),
        pair("ImageId", &config.ami_id),
        pair("InstanceType", &config.instance_type),
        pair("ClientToken", &lease_str),
        pair("InstanceInitiatedShutdownBehavior", "terminate"),
        pair("MetadataOptions.HttpEndpoint", "enabled"),
        pair("MetadataOptions.HttpTokens", "required"),
        pair("MetadataOptions.HttpPutResponseHopLimit", "1"),
        pair("SubnetId", &config.subnet_id),
        pair("UserData", &user_data),
        pair(
            "BlockDeviceMapping.1.DeviceName",
            config.effective_root_device_name(),
        ),
        pair(
            "BlockDeviceMapping.1.Ebs.VolumeSize",
            &config.root_volume_gib.to_string(),
        ),
        pair("BlockDeviceMapping.1.Ebs.VolumeType", "gp3"),
        pair("BlockDeviceMapping.1.Ebs.DeleteOnTermination", "true"),
        pair("BlockDeviceMapping.1.Ebs.Encrypted", "true"),
    ];

    for (idx, sg) in config.security_group_ids.iter().enumerate() {
        params.push((format!("SecurityGroupId.{}", idx + 1), sg.clone()));
    }

    if let Some(profile) = &config.iam_instance_profile {
        if profile.starts_with("arn:") {
            params.push(pair("IamInstanceProfile.Arn", profile));
        } else {
            params.push(pair("IamInstanceProfile.Name", profile));
        }
    }
    if let Some(key_name) = &config.key_name {
        params.push(pair("KeyName", key_name));
    }

    params.push(pair("TagSpecification.1.ResourceType", "instance"));
    let mut tag_idx = 1usize;
    push_tag(&mut params, &mut tag_idx, TAG_LEASE_KEY, &lease_str);
    push_tag(
        &mut params,
        &mut tag_idx,
        TAG_MANAGED_BY_KEY,
        TAG_MANAGED_BY_VALUE,
    );
    push_tag(&mut params, &mut tag_idx, TAG_OWNER_KEY, &config.owner_id);
    push_tag(
        &mut params,
        &mut tag_idx,
        "Name",
        &Bootstrap::machine_name(id),
    );
    for (key, value) in &config.extra_tags {
        push_tag(&mut params, &mut tag_idx, key, value);
    }

    Ok(params)
}

/// Builds EC2 `DescribeInstances` parameters scoped to one lease, owner, and subnet.
pub(crate) fn describe_by_lease_params(
    id: Uuid,
    owner_id: &str,
    subnet_id: &str,
    next_token: Option<&str>,
) -> Vec<(String, String)> {
    let mut params = vec![
        pair("Action", "DescribeInstances"),
        pair("Version", EC2_API_VERSION),
        pair("Filter.1.Name", "tag:mochiba:lease"),
        pair("Filter.1.Value.1", &id.to_string()),
        pair("Filter.2.Name", "tag:mochiba:managed-by"),
        pair("Filter.2.Value.1", TAG_MANAGED_BY_VALUE),
        pair("Filter.3.Name", "tag:mochiba:owner"),
        pair("Filter.3.Value.1", owner_id),
        pair("Filter.4.Name", "subnet-id"),
        pair("Filter.4.Value.1", subnet_id),
    ];
    if let Some(token) = next_token {
        params.push(pair("NextToken", token));
    }
    params
}

/// Builds EC2 `DescribeInstances` parameters for active Gatehouse instances scoped to owner and subnet.
pub(crate) fn describe_managed_params(
    owner_id: &str,
    subnet_id: &str,
    next_token: Option<&str>,
) -> Vec<(String, String)> {
    let mut params = vec![
        pair("Action", "DescribeInstances"),
        pair("Version", EC2_API_VERSION),
        pair("Filter.1.Name", "tag:mochiba:managed-by"),
        pair("Filter.1.Value.1", TAG_MANAGED_BY_VALUE),
        pair("Filter.2.Name", "tag:mochiba:owner"),
        pair("Filter.2.Value.1", owner_id),
        pair("Filter.3.Name", "subnet-id"),
        pair("Filter.3.Value.1", subnet_id),
        pair("Filter.4.Name", "instance-state-name"),
        pair("Filter.4.Value.1", "pending"),
        pair("Filter.4.Value.2", "running"),
        pair("Filter.4.Value.3", "stopping"),
        pair("Filter.4.Value.4", "stopped"),
        pair("MaxResults", "100"),
    ];
    if let Some(token) = next_token {
        params.push(pair("NextToken", token));
    }
    params
}

/// Builds EC2 `TerminateInstances` parameters for up to 100 instance IDs.
pub(crate) fn terminate_instances_params(instance_ids: &[String]) -> Vec<(String, String)> {
    let mut params = vec![
        pair("Action", "TerminateInstances"),
        pair("Version", EC2_API_VERSION),
    ];
    for (idx, instance_id) in instance_ids.iter().enumerate() {
        params.push((format!("InstanceId.{}", idx + 1), instance_id.clone()));
    }
    params
}

fn push_tag(params: &mut Vec<(String, String)>, idx: &mut usize, key: &str, value: &str) {
    params.push((format!("TagSpecification.1.Tag.{idx}.Key"), key.to_owned()));
    params.push((
        format!("TagSpecification.1.Tag.{idx}.Value"),
        value.to_owned(),
    ));
    *idx += 1;
}

fn pair(key: &str, value: &str) -> (String, String) {
    (key.to_owned(), value.to_owned())
}
