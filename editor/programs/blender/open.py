import sys

import bpy

path = sys.argv[sys.argv.index("--") + 1]
for held in list(bpy.data.objects):
    bpy.data.objects.remove(held)
bpy.ops.import_scene.gltf(filepath=path)
game = bpy.data.collections.new("The game")
bpy.context.scene.collection.children.link(game)
for held in list(bpy.context.scene.objects):
    # The importer adds shapes of its own to draw bones with, which are no part of the model.
    if not held.name.startswith("Icosphere"):
        for collection in list(held.users_collection):
            collection.objects.unlink(held)
        game.objects.link(held)
layers = bpy.context.view_layer
layers.active_layer_collection = layers.layer_collection.children[game.name]
bpy.ops.collection.exporter_add(name="IO_FH_gltf2")
export = game.exporters[0].export_properties
export.filepath = path
export.export_vertex_color = "ACTIVE"
export.export_lights = True
export.export_tangents = True
# Sampling writes every clip anew, those nobody touched too.
export.export_force_sampling = False
export.export_copyright = "opened from the game"
