//! Credential-free, bounded access to the public OpenRouter catalog.
use aidash_application::{Result, ports::ModelCatalog};
use aidash_domain::catalog::{CatalogModel, ZdrRoutes, eligible};
use async_trait::async_trait;
use serde::Deserialize;
use std::time::Duration;

pub struct OpenRouterCatalog {
	client: reqwest::Client,
	base_url: String,
}

impl OpenRouterCatalog {
	pub fn new(client: reqwest::Client) -> Self {
		Self {
			client,
			base_url: "https://openrouter.ai/api/v1".into(),
		}
	}
	#[cfg(feature = "test-support")]
	pub fn with_base_url_for_test(mut self, base_url: String) -> Self {
		self.base_url = base_url;
		self
	}
	async fn zdr(&self) -> Result<Vec<serde_json::Value>> {
		let response = self
			.client
			.get(format!("{}/endpoints/zdr", self.base_url))
			.timeout(Duration::from_secs(15))
			.send()
			.await
			.map_err(crate::http_error)?
			.error_for_status()
			.map_err(crate::http_error)?;
		let catalog: Zdr = crate::response::json(response, 8 * 1024 * 1024).await?;
		Ok(catalog.data)
	}
}

#[derive(Deserialize)]
struct Zdr {
	data: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Catalog {
	data: Vec<CatalogModel>,
}

#[async_trait]
impl ModelCatalog for OpenRouterCatalog {
	async fn models(&self) -> Result<Vec<CatalogModel>> {
		let response = self
			.client
			.get(format!("{}/models", self.base_url))
			.timeout(Duration::from_secs(15))
			.send()
			.await
			.map_err(crate::http_error)?
			.error_for_status()
			.map_err(crate::http_error)?;
		let catalog: Catalog = crate::response::json(response, 8 * 1024 * 1024).await?;
		Ok(eligible(catalog.data))
	}
	async fn zero_data_retention(&self) -> Result<std::collections::BTreeMap<String, ZdrRoutes>> {
		let zdr = self.zdr().await?;
		Ok(zdr
			.iter()
			.filter_map(|entry| entry["model_id"].as_str())
			.map(|model| (model.to_owned(), ZdrRoutes::of(&zdr, model)))
			.collect())
	}
}
