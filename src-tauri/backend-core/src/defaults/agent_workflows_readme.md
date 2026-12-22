# Workflows

Este archivo lo mantiene Notia: se lee pero no se edita, y vuelve a aparecer si se borra.

Un workflow es una cadena de scripts de `.agent/scripts` conectados como nodos: la salida de un script alimenta la entrada del siguiente. Además de los scripts hay dos nodos de Notia:

- **IA**: tiene su propio prompt. Recibe lo que le llega por los cables, devuelve sus salidas y puede elegir por qué rama sigue el workflow o detenerlo.
- **Imagen**: genera o edita una imagen con el modelo de imágenes, en la PC con Windows o Linux que lo tiene descargado.

Cada workflow es un archivo `nombre.json` de esta carpeta. Se arma en el panel **Workflows** (arrastrando o tocando «Agregar») o pidiéndoselo al asistente.

## Cómo corre

- Los nodos corren de a uno, en el orden de los cables. No hay ciclos.
- Un nodo que falla corta el workflow.
- Un nodo IA puede elegir una rama: los nodos de las otras ramas quedan omitidos.
- Lo pueden correr el asistente, las Acciones IA programadas, las Tareas IA y vos desde el panel.
- Corre en una computadora, nunca en Android. En Android se puede ver y editar.

## Salidas de los scripts

Para que un script se pueda encadenar, declará sus salidas en el encabezado, con la misma forma que los parámetros:

```python
"""
---
description: Lee los gastos de un CSV del banco.
readonly: true
parameters:
  - path (string, requerido): ruta del CSV dentro de la biblioteca
outputs:
  - gastos (array): lista de {fecha, monto, detalle}
  - total (number): suma de los montos
---
"""
```

El script imprime un objeto JSON con esas claves. Un script sin `outputs` igual se puede encadenar por su salida `result`, que trae todo lo que imprimió.

Una imagen viaja como referencia. Un parámetro `image` le llega al script como `{"path": "<ruta del PNG>"}`. Para devolver una, el script la guarda en la carpeta de la variable `NOTIA_WORKFLOW_RUN` e imprime `{"path": "<esa ruta>"}`.
