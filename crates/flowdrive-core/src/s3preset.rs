//! S3-compatible service presets: picking a service fills endpoint/region.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct S3Preset {
    pub id: &'static str,
    pub name: &'static str,
    /// `{region}` / `{account}` are substituted by the UI.
    pub endpoint: &'static str,
    pub default_region: &'static str,
    pub regions: &'static [&'static str],
    pub path_style: bool,
    /// Extra field the endpoint needs (e.g. Cloudflare account id).
    pub needs_account: bool,
}

pub const PRESETS: &[S3Preset] = &[
    S3Preset {
        id: "aws",
        name: "Amazon S3",
        endpoint: "https://s3.{region}.amazonaws.com",
        default_region: "ap-northeast-2",
        regions: &["ap-northeast-2", "ap-northeast-1", "us-east-1", "us-west-2", "eu-central-1", "ap-southeast-1"],
        path_style: false,
        needs_account: false,
    },
    S3Preset {
        id: "r2",
        name: "Cloudflare R2",
        endpoint: "https://{account}.r2.cloudflarestorage.com",
        default_region: "auto",
        regions: &["auto"],
        path_style: true,
        needs_account: true,
    },
    S3Preset {
        id: "b2",
        name: "Backblaze B2",
        endpoint: "https://s3.{region}.backblazeb2.com",
        default_region: "us-west-004",
        regions: &["us-west-004", "us-west-002", "us-east-005", "eu-central-003"],
        path_style: false,
        needs_account: false,
    },
    S3Preset {
        id: "wasabi",
        name: "Wasabi",
        endpoint: "https://s3.{region}.wasabisys.com",
        default_region: "ap-northeast-2",
        regions: &["ap-northeast-1", "ap-northeast-2", "us-east-1", "us-west-1", "eu-central-1"],
        path_style: false,
        needs_account: false,
    },
    S3Preset {
        id: "naver",
        name: "NAVER Cloud Object Storage",
        endpoint: "https://kr.object.ncloudstorage.com",
        default_region: "kr-standard",
        regions: &["kr-standard"],
        path_style: true,
        needs_account: false,
    },
    S3Preset {
        id: "nhn",
        name: "NHN Cloud Object Storage",
        endpoint: "https://{region}-api-object-storage.nhncloudservice.com",
        default_region: "kr1",
        regions: &["kr1", "kr2", "jp1"],
        path_style: true,
        needs_account: false,
    },
    S3Preset {
        id: "minio",
        name: "MinIO / 기타 S3 호환",
        endpoint: "",
        default_region: "us-east-1",
        regions: &[],
        path_style: true,
        needs_account: false,
    },
];

pub fn find(id: &str) -> Option<&'static S3Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

pub fn render_endpoint(p: &S3Preset, region: &str, account: &str) -> String {
    p.endpoint.replace("{region}", region).replace("{account}", account)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn presets_render() {
        let aws = find("aws").unwrap();
        assert_eq!(render_endpoint(aws, "ap-northeast-2", ""), "https://s3.ap-northeast-2.amazonaws.com");
        let r2 = find("r2").unwrap();
        assert_eq!(render_endpoint(r2, "auto", "abc"), "https://abc.r2.cloudflarestorage.com");
        assert!(PRESETS.iter().all(|p| p.id == "minio" || url::Url::parse(&render_endpoint(p, p.default_region, "x")).is_ok()));
    }
}
