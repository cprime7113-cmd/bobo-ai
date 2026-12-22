<p align="center">
  <img src="docs/gume.svg" width="100%" alt="Gume — Assistente de programação com IA local">
</p>

<p align="center">
  <strong>Windows x64</strong> &nbsp; · &nbsp; Rust + Slint &nbsp; · &nbsp; <a href="LICENSE">Licença MIT</a>
</p>

<p align="center">
  <a href="#primeiros-passos">Primeiros passos</a> &nbsp; / &nbsp;
  <a href="#motores-locais">Motores</a> &nbsp; / &nbsp;
  <a href="#privacidade-e-permissões">Privacidade</a> &nbsp; / &nbsp;
  <a href="docs/motores-locais.md">Diagnóstico</a> &nbsp; / &nbsp;
  <a href="https://github.com/cprime7113-cmd/gume/tree/develop">Desenvolvimento</a>
</p>

# Gume

Abra uma pasta, faça uma pergunta sobre o código e confira os arquivos que sustentam a resposta. O Gume conecta um modelo que roda no seu computador a ferramentas para explorar projetos, propor mudanças e pesquisar referências públicas.

> **Experimente primeiro em uma pasta de teste.** Peça ao agente que investigue uma decisão do programa antes de autorizar uma edição.

## Do código à resposta

| Você quer | Experimente pedir |
| :--- | :--- |
| Entender um projeto | “Encontre o ponto de entrada e explique o caminho até a primeira tela. Cite os arquivos e diga o que ficou sem conferir.” |
| Investigar uma falha | “Siga o clique em Salvar até a gravação no disco. Onde um erro pode passar despercebido? Só leia o projeto.” |
| Revisar uma alteração | “Compare a mudança com os testes existentes. Qual cenário ainda falta cobrir?” |
| Conferir uma referência | “Consulte a documentação oficial desta biblioteca e mostre a fonte da recomendação.” |

O **Chat** serve para conversar e analisar imagens quando o motor oferece visão. No **Agente**, você seleciona a pasta e acompanha as ferramentas usadas. Para pesquisar na Web, confira o modo ativo e as fontes abertas.

## Primeiros passos

O repositório distribui código-fonte. Motor de inferência e pesos do modelo são instalados separadamente. Você pode conhecer a interface antes de escolher um modelo.

### Compilar no Windows

1. Instale o [Git para Windows](https://git-scm.com/downloads/win) e as [ferramentas de compilação da Microsoft](https://learn.microsoft.com/cpp/overview/acquire-msvc). Selecione **Desenvolvimento para desktop com C++**, MSVC e Windows SDK.
2. Instale o [Rust estável com rustup](https://rust-lang.org/tools/install/) para `x86_64-pc-windows-msvc`.
3. Abra um novo PowerShell e execute os comandos abaixo. A primeira compilação baixa as dependências.

```powershell
git clone https://github.com/cprime7113-cmd/gume.git
Set-Location gume
cargo build --release --locked
.\target\release\gume.exe
```

Sem Git, use **Code → Download ZIP**, extraia os arquivos e execute os dois últimos comandos na pasta que contém `Cargo.toml`.

Na primeira abertura, escolha **Usar sem motor** para explorar a interface ou configure um servidor local para começar a conversar.

## Motores locais

### Meu servidor já está rodando. O que preencho?

Em **Motor local**, escolha o perfil do servidor, informe a URL base terminada em `/v1` e confira o identificador exato do modelo.

| Perfil | Endereço de exemplo | Identificador |
| :--- | :--- | :--- |
| llama.cpp | `http://127.0.0.1:8080/v1` | ID anunciado pelo servidor |
| Ollama | `http://127.0.0.1:11434/v1` | Nome local completo com a tag |
| LM Studio | `http://127.0.0.1:1234/v1` | ID do modelo servido |
| Endpoint OpenAI local | `http://127.0.0.1:<porta>/v1` | ID listado em `/v1/models` |

Use a porta real do seu servidor. Teste a conexão, salve o motor e envie uma pergunta curta. A consulta ao catálogo confirma o ID. Geração, ferramentas e visão precisam ser verificadas separadamente.

**Usa [Basalt](https://github.com/jesdga95/basalt)?** Para um servidor iniciado por você, escolha **Endpoint OpenAI local**. Reserve **Basalt (Gerenciado)** para uma instalação com a estrutura reconhecida pelo Gume.

[Resolver problemas de conexão, modelo ou interrupção →](docs/motores-locais.md)

## Privacidade e permissões

- **Pasta do projeto** · Confira o diretório selecionado e revise as alterações antes de autorizá-las. Use controle de versão e mantenha uma cópia dos arquivos importantes.
- **Internet** · A pesquisa pública envia consultas para serviços externos. Evite incluir segredos, dados pessoais e trechos privados. Confira o modo de pesquisa antes de enviar o pedido.
- **Comandos** · Desligar a Web do Gume não bloqueia a rede de um processo externo. Revise comandos, ferramentas MCP e servidores de linguagem separadamente.
- **Dados locais** · O projeto se chamava Bobo AI. A pasta legada `%LOCALAPPDATA%\BoboAI` foi mantida para preservar perfis e históricos em instalações que a utilizam.

## Versões e testes

| Versão | O que você encontra |
| :--- | :--- |
| [`main`](https://github.com/cprime7113-cmd/gume/tree/main) | Base pública do aplicativo, com chat, ferramentas de projeto e pesquisa com fontes. |
| [`develop`](https://github.com/cprime7113-cmd/gume/tree/develop) | Candidata V11 com navegação entre funções, registro de leituras e revisão visual de lojas. [Notas e limitações](https://github.com/cprime7113-cmd/gume/blob/develop/docs/v11.md). |

Para executar os testes padrão, use `cargo test --release --locked --bin gume`. Testes marcados como ignorados podem exigir um ambiente específico. Uma suíte aprovada não mede por si só a qualidade das respostas do modelo.

<details>
<summary>Ver demonstração histórica da pesquisa com fontes</summary>

![Aprovação da consulta, abertura de uma página e resposta com fonte](docs/demo/s20-demo-historica.gif)

Gravação de 25 segundos da S20, anterior à identidade Gume. A interface é real e o cenário usa dados simulados, sem rede ou inferência.

</details>

## Contribuições

Ao relatar um problema, indique a versão do Windows, a branch, o motor e os passos para reproduzir com dados fictícios. Remova credenciais, conversas e caminhos pessoais antes de anexar registros.

[Histórico](CHANGELOG.md) · [Dependências e procedência](DEPENDENCIAS.md) · [Licença MIT](LICENSE)

Desenvolvido com assistência de Codex e DeepSeek.
