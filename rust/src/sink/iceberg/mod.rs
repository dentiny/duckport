//! REST catalog setup and the Iceberg adapter for the shared COPY writer.
use crate::{
    error::Result,
    options::StorageConfig,
    sink::{DuckportSink, open_writer},
    storage, utils, validation,
};
use arrow_schema::{Schema, SchemaRef};
use iceberg_catalog_rest::{
    REST_CATALOG_PROP_URI, REST_CATALOG_PROP_WAREHOUSE, RestCatalogBuilder,
};
use open_arrow_sink_core::{Sink, WriteMode, WriteOptions};
use open_arrow_sink_iceberg::{
    IcebergTableSink, OpenDalStorageFactory,
    iceberg::{self, Catalog, CatalogBuilder, TableCreation, TableIdent},
};
use std::{collections::HashMap, io::Cursor, sync::Arc};

pub(crate) async fn open(
    identifier: &str,
    schema: SchemaRef,
    catalog_uri: &str,
    catalog_security: &crate::security::SecurityConfig,
    warehouse: &str,
    storage_root: &str,
    config: &StorageConfig,
    options: WriteOptions,
    ingestion: open_arrow_sink_layer::ParallelIngestionLayer,
) -> Result<DuckportSink> {
    let uri = url::Url::parse(catalog_uri)?;
    validation::validate_iceberg_catalog_uri(&uri)?;
    let identifier = identifier.split('.').collect::<Vec<_>>();
    validation::validate_iceberg_identifier(&identifier)?;
    let identifier = TableIdent::from_strs(identifier)?;
    let root = utils::sink_url(storage_root)?;
    validation::validate_iceberg_storage_root(&root)?;
    let metrics = open_arrow_sink_core::IoMetrics::default();
    let storage = storage::sink_storage_from_root(root, config)?.with_io_metrics(metrics.clone());
    let factory = OpenDalStorageFactory::new(storage);
    let mut props = HashMap::from([(
        REST_CATALOG_PROP_URI.into(),
        uri.as_str().trim_end_matches('/').to_owned(),
    )]);
    if !warehouse.is_empty() {
        props.insert(REST_CATALOG_PROP_WAREHOUSE.into(), warehouse.into());
    }
    if let Some(token) = validation::iceberg_catalog_token(catalog_security)? {
        props.insert("token".into(), token.to_owned());
    }
    let catalog = RestCatalogBuilder::default()
        .with_storage_factory(Arc::new(factory))
        .load("duckport", props)
        .await?;
    open_catalog(
        Arc::new(catalog),
        identifier,
        schema,
        options,
        ingestion,
        metrics,
    )
    .await
}

async fn load_or_create_table(
    catalog: &dyn Catalog,
    identifier: &TableIdent,
    schema: &Schema,
    mode: WriteMode,
) -> Result<iceberg::table::Table> {
    match mode {
        WriteMode::Create => {}
        WriteMode::Append => return Ok(catalog.load_table(identifier).await?),
        WriteMode::Overwrite => {
            return Err("Iceberg COPY supports create or APPEND; overwrite is unsupported".into());
        }
    }
    let catalog_input = catalog_arrow_schema(schema)?;
    let iceberg_schema = iceberg::arrow::arrow_schema_to_schema_auto_assign_ids(&catalog_input)?;
    // Check the round trip before mutating the catalog (e.g. generated columns).
    let output = iceberg::arrow::schema_to_arrow_schema(&iceberg_schema)?;
    let output = workspace_arrow_schema(&output)?;
    validation::validate_iceberg_schema(schema, &output)?;
    Ok(catalog
        .create_table(
            &identifier.namespace,
            TableCreation::builder()
                .name(identifier.name.clone())
                .schema(iceberg_schema)
                .build(),
        )
        .await?)
}

pub(crate) async fn open_catalog(
    catalog: Arc<dyn Catalog>,
    identifier: TableIdent,
    schema: SchemaRef,
    options: WriteOptions,
    ingestion: open_arrow_sink_layer::ParallelIngestionLayer,
    metrics: open_arrow_sink_core::IoMetrics,
) -> Result<DuckportSink> {
    // DuckPort owns table creation; the sink backend writes the resulting table
    // through its append-only transaction API.
    let mode = options.mode;
    let options = options.with_mode(WriteMode::Append);
    let sink = IcebergTableSink::new(catalog.clone());
    open_arrow_sink_core::validation::validate_options(&schema, &options, sink.capability())?;
    let table = load_or_create_table(catalog.as_ref(), &identifier, &schema, mode).await?;
    validation::validate_iceberg_table(&table)?;
    let output_schema = workspace_arrow_schema(&iceberg::arrow::schema_to_arrow_schema(
        table.metadata().current_schema(),
    )?)?;
    // DuckDB does not export Iceberg field IDs. Match names and types first,
    // then attach the catalog schema, including IDs and requiredness.
    validation::validate_iceberg_schema(&schema, &output_schema)?;
    let writer = open_writer(sink, identifier, output_schema.clone(), options, ingestion).await?;
    Ok(DuckportSink {
        metrics,
        summary: Default::default(),
        writer: Some(writer),
        schema,
        output_schema: Some(output_schema),
    })
}

// Iceberg 0.11 uses Arrow 58. IPC carries field IDs and metadata across majors.
fn catalog_arrow_schema(schema: &Schema) -> Result<arrow_schema_iceberg::SchemaRef> {
    let mut ipc = Vec::new();
    arrow_ipc::writer::StreamWriter::try_new(&mut ipc, schema)?.finish()?;
    Ok(arrow_ipc_iceberg::reader::StreamReader::try_new(Cursor::new(ipc), None)?.schema())
}

fn workspace_arrow_schema(schema: &arrow_schema_iceberg::Schema) -> Result<SchemaRef> {
    let mut ipc = Vec::new();
    arrow_ipc_iceberg::writer::StreamWriter::try_new(&mut ipc, schema)?.finish()?;
    Ok(arrow_ipc::reader::StreamReader::try_new(Cursor::new(ipc), None)?.schema())
}

mod ffi;
