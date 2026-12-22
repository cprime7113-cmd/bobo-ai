# Gume · Guia de colaboração

## Comece pela base certa

- Para uma melhoria nova, use `develop`. A `main` contém a base pública. Se a tarefa indicar outra candidata ou um commit específico, siga essa referência e anote qual usou.
- Confira `git status -sb`, `git log -1 --oneline` e `git worktree list`. Um diretório sem Git pode ser uma exportação antiga. Confira sua origem antes de integrar arquivos.
- Leia o registro da rodada se a equipe forneceu um. Identifique quem está trabalhando em cada módulo e registre sua parte. Se houver sobreposição, entregue alterações pequenas para revisão conjunta.
- Use uma branch e uma pasta próprias. Não copie um arquivo inteiro por cima de mudanças de outra pessoa.

## Onde procurar

| Assunto | Ponto de entrada |
| --- | --- |
| Tela, atalhos, eventos | [ui.slint](src/ui.slint) e [app.rs](src/app.rs) |
| Conversas e ferramentas | [chat.rs](src/chat.rs) |
| Intenção, execução e retomada | [task.rs](src/task.rs), [task_runner.rs](src/task_runner.rs) e [task_store.rs](src/task_store.rs) |
| Busca e mapa | [search.rs](src/search.rs) e [repomap.rs](src/repomap.rs) |
| Motor e perfis | [engine.rs](src/engine.rs) |
| Pesquisa pública | [auto_policy.rs](src/auto_policy.rs) e [web.rs](src/web.rs) |
| Criação de arquivos e verificação | [creation.rs](src/creation.rs) |

## Validar a mudança

Use o diretório de compilação da própria cópia. Um cache de outra árvore pode reutilizar recursos de Windows incorretos. No PowerShell, dentro da pasta que contém Cargo.toml, confira o destino antes de iniciar.

```powershell
$env:CARGO_TARGET_DIR = Join-Path (Get-Location).Path 'target'
cargo test --release --locked --features qa --bin gume
git diff --check
git status -sb
```

Se a equipe já reservou outro diretório exclusivo, mantenha esse destino. Avalie também os testes do módulo editado. Para mudanças em interface, registre resolução e resultado visual. Para inferência real, registre motor, modelo, método e limites. Combine o uso da GPU com as outras frentes.

## Entrega para integração

1. Informe branch, commit de base e versão testada.
2. Liste arquivos, efeito da mudança e possível conflito.
3. Registre comandos, aprovações, falhas e testes ignorados. Separe simulações de ensaios com o modelo real.
4. Entregue commit ou patch e descreva o que falta verificar. Atualize o registro da rodada.
5. Preserve históricos, credenciais, pesos, artefatos de compilação e dados particulares fora do Git. Diferencie uma mudança local de uma publicação e de uma instalação.
