mod cache_commands;
mod edu_capture;
mod edu_probe;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use clap::{Parser, Subcommand};
use graph::Graph;
use session::{DEFAULT_ENDPOINT, Session};

type BoxedResult<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(Parser)]
#[command(
    name = "teams-probe",
    about = "Read-only end-to-end check of the Teams session, Graph and cache layers"
)]
struct Arguments {
    #[arg(long, default_value = DEFAULT_ENDPOINT)]
    endpoint: String,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Me,
    Chats {
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Refresh chats, teams and channels into the cache, then read them back from it.
    Sync {
        #[arg(long)]
        database: Option<PathBuf>,
        #[arg(long, default_value_t = 200)]
        chat_limit: usize,
    },
    /// Open a chat or channel by title substring and print counts and timings only.
    Open {
        title: String,
        #[arg(long)]
        database: Option<PathBuf>,
    },
    /// Read-only education check: granted scopes, status codes and counts, no content.
    Edu {
        /// Try this Entra client id for the Assignments nested-app token.
        #[arg(long)]
        client_id: Option<String>,
        /// Try this nested-app redirect URI instead of the built-in guesses.
        #[arg(long)]
        redirect_uri: Option<String>,
    },
    /// After opening Assignments in the Teams tab: which tokens and services it uses. Ids hidden.
    EduCapture,
}

async fn run(arguments: Arguments) -> BoxedResult<()> {
    let started = Instant::now();
    let endpoint = arguments.endpoint.clone();
    let graph = Graph::new(Session::connect(&arguments.endpoint).await?);
    match arguments.command {
        Command::Me => {
            let me = graph.me().await?;
            println!("{} ({})", me.display_name.as_deref().unwrap_or("?"), me.id);
        }
        Command::Chats { limit } => {
            let me = graph.me().await?;
            let chats = teams_core::native::NativeChats::new(graph.session())
                .first_page(limit)
                .await?
                .items;
            for chat in chats {
                let last = chat
                    .last_message_time()
                    .map(|time| time.format("%Y-%m-%d %H:%M UTC").to_string())
                    .unwrap_or_else(|| "-".to_owned());
                println!("{last}  {}", chat.title(&me.id));
            }
        }
        Command::Sync {
            database,
            chat_limit,
        } => cache_commands::sync(graph, database, chat_limit).await?,
        Command::Open { title, database } => cache_commands::open(graph, database, &title).await?,
        Command::EduCapture => edu_capture::run(graph.session(), &endpoint).await,
        Command::Edu {
            client_id,
            redirect_uri,
        } => {
            edu_probe::run(
                graph.session(),
                edu_probe::Options {
                    client_id,
                    redirect_uri,
                },
            )
            .await
        }
    }
    eprintln!("done in {} ms", started.elapsed().as_millis());
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Arguments::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
