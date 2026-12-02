//! Materialize creation-order ranks once, then look up each Thread by its id.
use reinhardt::query::{
	Alias, Expr, ExprTrait, PostgresQueryBuilder, Query, QueryStatementBuilder,
	types::{OrderExpr, WindowStatement},
};

pub(crate) fn forward() -> String {
	let a = Alias::new;
	let window = WindowStatement {
		partition_by: vec![Expr::col("tenant").into(), Expr::col("node").into()],
		order_by: vec![OrderExpr::new("created_at"), OrderExpr::new("id")],
		frame: None,
	};
	let ranks = Query::select()
		.column(a("id"))
		.expr_as(Expr::row_number().over(window), a("number"))
		.from(a("threads"))
		.to_string(PostgresQueryBuilder);
	let rank = Query::select()
		.column(a("number"))
		.from(a("thread_ranks"))
		.and_where(Expr::col((a("thread_ranks"), a("id"))).equals((a("threads"), a("id"))))
		.to_owned();
	let cards = Query::update()
		.table(a("threads"))
		.value_expr(a("card_number"), Expr::subquery(rank))
		.to_string(PostgresQueryBuilder);
	let max = Query::select()
		.expr(Expr::cust("COALESCE(MAX(card_number), 0)"))
		.from(a("threads"))
		.and_where(Expr::col((a("threads"), a("tenant"))).equals((a("nodes"), a("tenant"))))
		.and_where(Expr::col((a("threads"), a("node"))).equals((a("nodes"), a("name"))))
		.to_owned();
	let counters = Query::update()
		.table(a("nodes"))
		.value_expr(a("last_card_number"), Expr::subquery(max))
		.to_string(PostgresQueryBuilder);
	// Reinhardt has no temporary CREATE TABLE AS ... ON COMMIT DROP operation.
	format!(
		"SET LOCAL aidash.scope = 'deployment';\nCREATE TEMPORARY TABLE thread_ranks ON COMMIT DROP AS {ranks};\nALTER TABLE thread_ranks ADD PRIMARY KEY (id);\n{cards};\n{counters};\n"
	)
}
