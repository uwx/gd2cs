class_name Actor
extends Node2D

signal moved(distance)

var speed_value = 3


func step(times = 1):
	for i in times:
		position += Vector2(speed_value, 0)
	moved.emit(position.x)
