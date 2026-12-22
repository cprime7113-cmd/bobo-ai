# Histórico

## Alterações ainda sem versão

### Candidata V11 em desenvolvimento

- Mapa com cobertura, navegação entre funções e registro dos trechos lidos na auditoria local.
- Acompanhamento de tarefas, prévia local e revisão visual de lojas em motores compatíveis.
- Módulo de inspeção incluído em `inspect/`. Consulte as [notas da V11](docs/v11.md) antes de testar.

### Base anterior

- O Chat entrega o primeiro trecho visível assim que o recebe, inclusive quando chega junto dos cabeçalhos HTTP.
- Parar também fecha uma conexão que acabou de chegar depois do cancelamento.
- Em motores compatíveis, o estado de conexão diferencia o ID selecionado de outros modelos anunciados.
- [Guia para configurar e diagnosticar motores locais](docs/motores-locais.md).

## S20 — pesquisa pública sob demanda

- Termos e destinos sujeitos à revisão e à autorização do turno.
- Trechos de páginas abertas identificados por números e citações montadas pelo aplicativo.
- Uma revisão local, sem novo acesso à rede, e abstenção quando falta suporte para a resposta.
- Na árvore de distribuição de fontes: recurso gráfico neutro gerado no build e fixtures independentes do caminho da instalação usada nos testes.
