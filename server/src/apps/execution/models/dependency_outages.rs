use reinhardt::{db::orm::Json, model};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[model(app_label = "execution", table_name = "dependency_outages")]
#[derive(Serialize, Deserialize)]
pub struct DependencyOutage {
	#[field(primary_key = true, field_type = "text")]
	pub id: String,
	#[field(field_type = "text")]
	pub tenant: String,
	#[field(field_type = "text")]
	pub kind: String,
	#[field]
	pub state: Json<Value>,
}
